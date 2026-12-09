# coding: utf-8
"""
{{BANNER}}
"""

from __future__ import annotations

import asyncio
import base64
import dataclasses as _dc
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
FileValue = bytes | tuple[str, bytes] | tuple[str, bytes, str]


@_dc.dataclass(slots=True)
class HttpResponse:
    """Normalized async HTTP response returned by an :class:`AsyncTransport`."""

    status_code: int
    reason: str
    headers: dict[str, str]
    content: bytes


class AsyncTransport(_t.Protocol):
    """Pluggable async HTTP transport interface (implemented by httpx & stdlib adapters)."""

    async def send(
        self,
        method: str,
        url: str,
        *,
        headers: dict[str, str],
        content: bytes | None = None,
        timeout: float | None = None,
    ) -> HttpResponse: ...

    async def aclose(self) -> None: ...


class HttpxTransport:
    """Async transport backed by :class:`httpx.AsyncClient`."""

    def __init__(
        self,
        client: _t.Any = None,
        *,
        timeout: float | None = 30.0,
        verify: bool = True,
    ) -> None:
        if client is not None:
            self._client = client
            self._owns_client = False
        else:
            import httpx  # type: ignore[import-not-found]

            self._client = httpx.AsyncClient(timeout=timeout, verify=verify)
            self._owns_client = True

    async def send(
        self,
        method: str,
        url: str,
        *,
        headers: dict[str, str],
        content: bytes | None = None,
        timeout: float | None = None,
    ) -> HttpResponse:
        kwargs: dict[str, _t.Any] = {"headers": headers}
        if content is not None:
            kwargs["content"] = content
        if timeout is not None:
            kwargs["timeout"] = timeout
        resp = await self._client.request(method, url, **kwargs)
        return HttpResponse(
            status_code=int(resp.status_code),
            reason=str(getattr(resp, "reason_phrase", "")),
            headers=dict(resp.headers.items()),
            content=bytes(resp.content),
        )

    async def aclose(self) -> None:
        if self._owns_client:
            await self._client.aclose()


class StdlibAsyncTransport:
    """Zero-dependency offline-safe async transport built on :mod:`asyncio` + :mod:`urllib.request`.

    Automatically selected when ``httpx`` is not installed in the runtime environment.
    """

    def __init__(
        self,
        opener: urllib.request.OpenerDirector | None = None,
    ) -> None:
        self._opener = opener if opener is not None else urllib.request.build_opener()

    def _send_sync(
        self,
        method: str,
        url: str,
        headers: dict[str, str],
        content: bytes | None,
        timeout: float | None,
    ) -> HttpResponse:
        req = urllib.request.Request(url, data=content, headers=headers, method=method)
        try:
            with self._opener.open(req, timeout=timeout) as resp:
                return HttpResponse(
                    status_code=int(getattr(resp, "status", 200)),
                    reason=str(getattr(resp, "reason", "OK")),
                    headers=dict(resp.headers.items()),
                    content=resp.read(),
                )
        except urllib.error.HTTPError as err:
            raw = err.read() if err.fp is not None else b""
            return HttpResponse(
                status_code=int(err.code),
                reason=str(err.reason),
                headers=dict(err.headers.items()),
                content=raw,
            )

    async def send(
        self,
        method: str,
        url: str,
        *,
        headers: dict[str, str],
        content: bytes | None = None,
        timeout: float | None = None,
    ) -> HttpResponse:
        return await asyncio.to_thread(
            self._send_sync, method, url, headers, content, timeout
        )

    async def aclose(self) -> None:
        return None


def _default_transport(
    configuration: Configuration,
    timeout: float | None,
    http_client: _t.Any = None,
) -> AsyncTransport:
    if http_client is not None:
        return HttpxTransport(client=http_client, timeout=timeout, verify=configuration.verify_ssl)
    try:
        import httpx  # noqa: F401  # type: ignore[import-not-found]
    except ImportError:
        return StdlibAsyncTransport()
    return HttpxTransport(timeout=timeout, verify=configuration.verify_ssl)


class AsyncApiClient:
    """Modern Python 3.10+ async HTTP client using ``httpx.AsyncClient`` with stdlib fallback."""

    def __init__(
        self,
        configuration: Configuration | None = None,
        *,
        timeout: float | None = None,
        transport: AsyncTransport | None = None,
        http_client: _t.Any = None,
    ) -> None:
        self.configuration = configuration if configuration is not None else Configuration()
        self.timeout = timeout if timeout is not None else self.configuration.timeout
        self.transport: AsyncTransport = (
            transport
            if transport is not None
            else _default_transport(self.configuration, self.timeout, http_client=http_client)
        )

    async def __aenter__(self) -> AsyncApiClient:
        return self

    async def __aexit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        tb: _t.Any,
    ) -> None:
        await self.aclose()

    async def aclose(self) -> None:
        """Close the underlying async HTTP transport / connection pool."""
        await self.transport.aclose()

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
                "{" + name + "}",
                urllib.parse.quote(self.parameter_to_string(value), safe=""),
            )
        return path

    def _build_query(
        self,
        query_params: _t.Sequence[tuple[str, _t.Any]],
        collection_formats: _t.Mapping[str, str],
    ) -> list[tuple[str, str]]:
        out: list[tuple[str, str]] = []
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
        headers: dict[str, str],
        query: list[tuple[str, str]],
        cookies: dict[str, str],
    ) -> None:
        cfg = self.configuration
        for helper in cfg.auth_helpers:
            helper.apply(headers, query, cookies)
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
                    raw = f"{cfg.username or ''}:{cfg.password or ''}".encode("utf-8")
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
        fields: _t.Sequence[tuple[str, _t.Any]],
        files: _t.Sequence[tuple[str, _t.Any]],
    ) -> tuple[bytes, str]:
        boundary = "----openapi-generator-rs-" + uuid.uuid4().hex
        chunks: list[bytes] = []
        for name, value in fields:
            if value is None:
                continue
            values = value if isinstance(value, (list, tuple)) else [value]
            for v in values:
                text = (
                    v
                    if isinstance(v, str)
                    else (
                        json.dumps(v)
                        if isinstance(v, (dict, list))
                        else AsyncApiClient.parameter_to_string(v)
                    )
                )
                chunks.append(
                    f'--{boundary}\r\nContent-Disposition: form-data; name="{name}"\r\n\r\n'.encode(
                        "utf-8"
                    )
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
                        f'--{boundary}\r\nContent-Disposition: form-data; name="{name}"; '
                        f'filename="{filename}"\r\nContent-Type: {ctype}\r\n\r\n'
                    ).encode("utf-8")
                    + content
                    + b"\r\n"
                )
        chunks.append(f"--{boundary}--\r\n".encode("utf-8"))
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
    async def call_api(
        self,
        method: str,
        path: str,
        *,
        path_params: _t.Mapping[str, _t.Any] | None = None,
        query_params: _t.Sequence[tuple[str, _t.Any]] | None = None,
        header_params: _t.Mapping[str, _t.Any] | None = None,
        cookie_params: _t.Mapping[str, _t.Any] | None = None,
        body: _t.Any = None,
        content_type: str | None = None,
        form_params: _t.Sequence[tuple[str, _t.Any]] | None = None,
        files: _t.Sequence[tuple[str, _t.Any]] | None = None,
        auth: _t.Sequence[str] = (),
        response_kind: str = "json",
        error_types: _t.Mapping[str, ErrorDecoder] | None = None,
        collection_formats: _t.Mapping[str, str] | None = None,
    ) -> _t.Any:
        cfg = self.configuration
        url = cfg.host.rstrip("/") + self._render_path(path, path_params or {})
        query = self._build_query(query_params or [], collection_formats or {})
        headers: dict[str, str] = dict(cfg.default_headers)
        for name, value in (header_params or {}).items():
            if value is not None:
                if isinstance(value, (list, tuple)):
                    headers[name] = ",".join(self.parameter_to_string(v) for v in value)
                else:
                    headers[name] = self.parameter_to_string(value)
        cookies: dict[str, str] = {
            k: self.parameter_to_string(v)
            for k, v in (cookie_params or {}).items()
            if v is not None
        }
        self._apply_auth(auth, headers, query, cookies)
        if cookies:
            headers["Cookie"] = "; ".join(
                f"{k}={urllib.parse.quote(v)}" for k, v in cookies.items()
            )
        if response_kind == "json":
            headers.setdefault("Accept", "application/json")

        data: bytes | None = None
        if content_type is not None and content_type.startswith("multipart/"):
            data, headers["Content-Type"] = self._encode_multipart(
                form_params or [], files or []
            )
        elif content_type == "application/x-www-form-urlencoded":
            pairs = [
                (k, self.parameter_to_string(v))
                for k, v in (form_params or [])
                if v is not None
            ]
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

        response = await self.transport.send(
            method,
            url,
            headers=headers,
            content=data,
            timeout=self.timeout,
        )
        ctype = response.headers.get("Content-Type") or response.headers.get("content-type") or ""
        if response.status_code < 200 or response.status_code >= 300:
            status = str(response.status_code)
            decoded = self._decode(response.content, ctype, "json")
            model = None
            decoders = error_types or {}
            decoder = (
                decoders.get(status)
                or decoders.get(status[0] + "XX")
                or decoders.get("default")
            )
            if decoder is not None and decoded is not None:
                try:
                    model = decoder(decoded)
                except (KeyError, TypeError, ValueError):
                    model = None
            raise ApiException(
                status=response.status_code,
                reason=response.reason,
                body=response.content.decode("utf-8", errors="replace"),
                headers=response.headers,
                model=model,
            )
        return self._decode(response.content, ctype, response_kind)


ApiClient = AsyncApiClient
