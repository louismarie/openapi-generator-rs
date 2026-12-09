# coding: utf-8
"""
{{BANNER}}
"""

from __future__ import annotations

import base64
import enum as _enum
import json
import mimetypes
import typing as _t
import urllib.error
import urllib.parse
import urllib.request
import uuid

from {{PACKAGE}}.configuration import AUTH_SETTINGS, Configuration
from {{PACKAGE}}.exceptions import ApiException

ErrorDecoder = _t.Callable[[_t.Any], _t.Any]
FileValue = _t.Union[bytes, _t.Tuple[str, bytes], _t.Tuple[str, bytes, str]]


class ApiClient:
    """Minimal, dependency-free HTTP transport built on :mod:`urllib.request`."""

    def __init__(
        self,
        configuration: _t.Optional[Configuration] = None,
        timeout: _t.Optional[float] = 30.0,
        opener: _t.Optional[urllib.request.OpenerDirector] = None,
    ) -> None:
        self.configuration = configuration if configuration is not None else Configuration()
        self.timeout = timeout
        self.opener = opener if opener is not None else urllib.request.build_opener()

    # ------------------------------------------------------------------ helpers
    @staticmethod
    def parameter_to_string(value: _t.Any) -> str:
        if isinstance(value, bool):
            return "true" if value else "false"
        if isinstance(value, _enum.Enum):
            return str(value.value)
        if hasattr(value, "isoformat"):
            return str(value.isoformat())
        if hasattr(value, "value") and not isinstance(value, (str, bytes, int, float)):
            return str(value.value)
        if isinstance(value, (dict, list)):
            return json.dumps(value)
        return str(value)

    def _render_path(self, path: str, path_params: _t.Mapping[str, _t.Any]) -> str:
        for name, value in path_params.items():
            path = path.replace(
                "{" + name + "}", urllib.parse.quote(self.parameter_to_string(value), safe="")
            )
        return path

    def _build_query(
        self,
        query_params: _t.Sequence[_t.Tuple[str, _t.Any]],
        collection_formats: _t.Mapping[str, str],
    ) -> _t.List[_t.Tuple[str, str]]:
        out: _t.List[_t.Tuple[str, str]] = []
        for name, value in query_params:
            if value is None:
                continue
            if isinstance(value, (list, tuple, set)):
                items = [self.parameter_to_string(v) for v in value]
                fmt = collection_formats.get(name, "multi")
                if fmt == "multi":
                    out.extend((name, item) for item in items)
                else:
                    sep = {"csv": ",", "ssv": " ", "tsv": "\t", "pipes": "|"}.get(fmt, ",")
                    out.append((name, sep.join(items)))
            else:
                out.append((name, self.parameter_to_string(value)))
        return out

    def _apply_auth(
        self,
        auth: _t.Sequence[str],
        headers: _t.Dict[str, str],
        query: _t.List[_t.Tuple[str, str]],
        cookies: _t.Dict[str, str],
    ) -> None:
        cfg = self.configuration
        for name in auth:
            setting = AUTH_SETTINGS.get(name)
            if setting is None:
                continue
            kind = setting["type"]
            if kind in ("bearer", "oauth2"):
                token = cfg.get_access_token(name)
                if token:
                    headers["Authorization"] = "Bearer " + token
            elif kind == "basic":
                if cfg.username is not None or cfg.password is not None:
                    raw = "{}:{}".format(cfg.username or "", cfg.password or "").encode("utf-8")
                    headers["Authorization"] = "Basic " + base64.b64encode(raw).decode("ascii")
            elif kind == "api_key":
                key_name = setting["key"]
                value = cfg.get_api_key(name, key_name)
                if value is None:
                    continue
                where = setting["in"]
                if where == "query":
                    query.append((key_name, value))
                elif where == "cookie":
                    cookies[key_name] = value
                else:
                    headers[key_name] = value

    @staticmethod
    def _encode_multipart(
        fields: _t.Sequence[_t.Tuple[str, _t.Any]],
        files: _t.Sequence[_t.Tuple[str, _t.Any]],
    ) -> _t.Tuple[bytes, str]:
        boundary = "----openapi-generator-rs-" + uuid.uuid4().hex
        chunks: _t.List[bytes] = []
        for name, value in fields:
            if value is None:
                continue
            values = value if isinstance(value, (list, tuple)) else [value]
            for v in values:
                text = v if isinstance(v, str) else (json.dumps(v) if isinstance(v, (dict, list)) else ApiClient.parameter_to_string(v))
                chunks.append(
                    (
                        "--{}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n".format(boundary, name)
                    ).encode("utf-8")
                    + text.encode("utf-8")
                    + b"\r\n"
                )
        for name, value in files:
            if value is None:
                continue
            values = value if isinstance(value, list) else [value]
            for v in values:
                filename, content, ctype = name, b"", "application/octet-stream"
                if isinstance(v, (bytes, bytearray)):
                    content = bytes(v)
                elif isinstance(v, tuple):
                    filename = str(v[0])
                    content = bytes(v[1])
                    if len(v) > 2:
                        ctype = str(v[2])
                    else:
                        ctype = mimetypes.guess_type(filename)[0] or ctype
                elif hasattr(v, "read"):
                    content = v.read()
                    filename = getattr(v, "name", name)
                chunks.append(
                    (
                        "--{}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\n"
                        "Content-Type: {}\r\n\r\n".format(boundary, name, filename, ctype)
                    ).encode("utf-8")
                    + content
                    + b"\r\n"
                )
        chunks.append("--{}--\r\n".format(boundary).encode("utf-8"))
        return b"".join(chunks), "multipart/form-data; boundary=" + boundary

    @staticmethod
    def _is_json(content_type: str) -> bool:
        base = content_type.split(";")[0].strip().lower()
        return base == "application/json" or base.endswith("+json")

    def _decode(self, raw: bytes, content_type: str, response_kind: str) -> _t.Any:
        if response_kind == "none":
            return None
        if response_kind == "binary":
            return raw
        text = raw.decode("utf-8") if raw else ""
        if response_kind == "text":
            return text
        if not text:
            return None
        try:
            return json.loads(text)
        except ValueError:
            return text

    # --------------------------------------------------------------- transport
    def call_api(
        self,
        method: str,
        path: str,
        *,
        path_params: _t.Optional[_t.Mapping[str, _t.Any]] = None,
        query_params: _t.Optional[_t.Sequence[_t.Tuple[str, _t.Any]]] = None,
        header_params: _t.Optional[_t.Mapping[str, _t.Any]] = None,
        cookie_params: _t.Optional[_t.Mapping[str, _t.Any]] = None,
        body: _t.Any = None,
        content_type: _t.Optional[str] = None,
        form_params: _t.Optional[_t.Sequence[_t.Tuple[str, _t.Any]]] = None,
        files: _t.Optional[_t.Sequence[_t.Tuple[str, _t.Any]]] = None,
        auth: _t.Sequence[str] = (),
        response_kind: str = "json",
        error_types: _t.Optional[_t.Mapping[str, ErrorDecoder]] = None,
        collection_formats: _t.Optional[_t.Mapping[str, str]] = None,
    ) -> _t.Any:
        cfg = self.configuration
        url = cfg.host.rstrip("/") + self._render_path(path, path_params or {})
        query = self._build_query(query_params or [], collection_formats or {})
        headers: _t.Dict[str, str] = dict(cfg.default_headers)
        for name, value in (header_params or {}).items():
            if value is not None:
                if isinstance(value, (list, tuple)):
                    headers[name] = ",".join(self.parameter_to_string(v) for v in value)
                else:
                    headers[name] = self.parameter_to_string(value)
        cookies: _t.Dict[str, str] = {
            k: self.parameter_to_string(v) for k, v in (cookie_params or {}).items() if v is not None
        }
        self._apply_auth(auth, headers, query, cookies)
        if cookies:
            headers["Cookie"] = "; ".join(
                "{}={}".format(k, urllib.parse.quote(v)) for k, v in cookies.items()
            )
        if response_kind == "json":
            headers.setdefault("Accept", "application/json")

        data: _t.Optional[bytes] = None
        if content_type is not None and content_type.startswith("multipart/"):
            data, headers["Content-Type"] = self._encode_multipart(form_params or [], files or [])
        elif content_type == "application/x-www-form-urlencoded":
            pairs = [(k, self.parameter_to_string(v)) for k, v in (form_params or []) if v is not None]
            data = urllib.parse.urlencode(pairs).encode("utf-8")
            headers["Content-Type"] = content_type
        elif body is not None:
            if isinstance(body, (bytes, bytearray)):
                data = bytes(body)
            elif isinstance(body, str) and not self._is_json(content_type or ""):
                data = body.encode("utf-8")
            else:
                data = json.dumps(body).encode("utf-8")
            headers["Content-Type"] = content_type or "application/json"

        if query:
            url += "?" + urllib.parse.urlencode(query)
        request = urllib.request.Request(url, data=data, headers=headers, method=method)
        try:
            with self.opener.open(request, timeout=self.timeout) as response:
                raw = response.read()
                ctype = response.headers.get("Content-Type", "") or ""
        except urllib.error.HTTPError as err:
            raw = err.read() if err.fp is not None else b""
            status = str(err.code)
            decoded = self._decode(raw, err.headers.get("Content-Type", "") or "", "json")
            model = None
            decoders = error_types or {}
            decoder = decoders.get(status) or decoders.get(status[0] + "XX") or decoders.get("default")
            if decoder is not None and decoded is not None:
                try:
                    model = decoder(decoded)
                except (KeyError, TypeError, ValueError):
                    model = None
            raise ApiException(
                status=err.code,
                reason=str(err.reason),
                body=raw.decode("utf-8", errors="replace"),
                headers=dict(err.headers.items()),
                model=model,
            ) from None
        return self._decode(raw, ctype, response_kind)
