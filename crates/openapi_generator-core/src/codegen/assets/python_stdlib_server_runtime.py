# coding: utf-8
"""
{{BANNER}}
"""

from __future__ import annotations

import contextvars
import dataclasses
import datetime
import decimal
import http.cookies
import http.server
import json
import re
import typing as _t
import urllib.parse

from {{PACKAGE}} import serde as _serde

_CURRENT_REQUEST: contextvars.ContextVar[Request | None] = contextvars.ContextVar(
    "{{PACKAGE}}_current_request", default=None
)


def current_request() -> Request | None:
    """Return the active HTTP request for the current handler invocation, if any."""
    return _CURRENT_REQUEST.get()


class HttpError(Exception):
    """Structured HTTP error automatically serialized to JSON by the router."""

    def __init__(
        self,
        status: int,
        message: str,
        *,
        code: str = "http_error",
        details: dict[str, _t.Any] | None = None,
        headers: dict[str, str] | None = None,
    ) -> None:
        super().__init__(message)
        self.status = int(status)
        self.message = message
        self.code = code
        self.details = details
        self.headers = dict(headers) if headers else {}

    def to_response(self) -> Response:
        payload: dict[str, _t.Any] = {
            "error": self.message,
            "code": self.code,
            "status": self.status,
        }
        if self.details is not None:
            payload["details"] = self.details
        return Response.json(payload, status=self.status, headers=self.headers)


class BadRequestError(HttpError):
    def __init__(self, message: str, *, details: dict[str, _t.Any] | None = None) -> None:
        super().__init__(400, message, code="bad_request", details=details)


class ValidationError(HttpError):
    def __init__(self, message: str, *, details: dict[str, _t.Any] | None = None) -> None:
        super().__init__(400, message, code="validation_error", details=details)


class UnauthorizedError(HttpError):
    def __init__(self, message: str = "Unauthorized") -> None:
        super().__init__(401, message, code="unauthorized")


class ForbiddenError(HttpError):
    def __init__(self, message: str = "Forbidden") -> None:
        super().__init__(403, message, code="forbidden")


class NotFoundError(HttpError):
    def __init__(self, message: str = "Not Found") -> None:
        super().__init__(404, message, code="not_found")


class MethodNotAllowedError(HttpError):
    def __init__(self, method: str, allowed: list[str]) -> None:
        allow_val = ", ".join(sorted(set(allowed)))
        super().__init__(
            405,
            f"Method {method} not allowed",
            code="method_not_allowed",
            details={"allowed": sorted(set(allowed))},
            headers={"Allow": allow_val},
        )


class NotImplementedApiError(HttpError):
    def __init__(self, operation_id: str) -> None:
        super().__init__(
            501,
            f"Operation '{operation_id}' is not implemented",
            code="not_implemented",
            details={"operationId": operation_id},
        )


@dataclasses.dataclass
class Request:
    """Normalized incoming HTTP request passed through the regex router."""

    method: str
    path: str
    raw_query: str
    path_params: dict[str, str]
    query_params: dict[str, list[str]]
    headers: dict[str, str]
    cookies: dict[str, str]
    body: bytes

    def header(self, name: str, default: str | None = None) -> str | None:
        return self.headers.get(name.lower(), default)

    def query(self, name: str, default: str | None = None) -> str | None:
        vals = self.query_params.get(name)
        if not vals:
            return default
        return vals[0]

    def query_list(self, name: str) -> list[str]:
        return list(self.query_params.get(name, []))

    def text(self, encoding: str = "utf-8") -> str:
        return self.body.decode(encoding, errors="replace")

    def json(self) -> _t.Any:
        if not self.body:
            raise BadRequestError("Request body is empty; expected JSON")
        try:
            return json.loads(self.body.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise BadRequestError(
                f"Invalid JSON request body: {exc}",
                details={"reason": str(exc)},
            ) from exc

    def form(self) -> dict[str, list[str]]:
        return urllib.parse.parse_qs(self.text(), keep_blank_values=True)


@dataclasses.dataclass
class Response:
    """HTTP response returned by generated route adapters or custom handlers."""

    status: int = 200
    body: bytes = b""
    headers: dict[str, str] = dataclasses.field(default_factory=dict)
    content_type: str | None = "application/json; charset=utf-8"

    @classmethod
    def json(
        cls,
        data: _t.Any,
        *,
        status: int = 200,
        headers: dict[str, str] | None = None,
    ) -> Response:
        encoded = json.dumps(_serde.to_jsonable(data)).encode("utf-8")
        return cls(
            status=status,
            body=encoded,
            headers=dict(headers) if headers else {},
            content_type="application/json; charset=utf-8",
        )

    @classmethod
    def text(
        cls,
        content: str,
        *,
        status: int = 200,
        content_type: str = "text/plain; charset=utf-8",
        headers: dict[str, str] | None = None,
    ) -> Response:
        return cls(
            status=status,
            body=content.encode("utf-8"),
            headers=dict(headers) if headers else {},
            content_type=content_type,
        )

    @classmethod
    def bytes(
        cls,
        content: bytes,
        *,
        status: int = 200,
        content_type: str = "application/octet-stream",
        headers: dict[str, str] | None = None,
    ) -> Response:
        return cls(
            status=status,
            body=bytes(content),
            headers=dict(headers) if headers else {},
            content_type=content_type,
        )

    @classmethod
    def no_content(cls, *, headers: dict[str, str] | None = None) -> Response:
        return cls(
            status=204,
            body=b"",
            headers=dict(headers) if headers else {},
            content_type=None,
        )

    @classmethod
    def error(
        cls,
        status: int,
        message: str,
        *,
        code: str = "http_error",
        details: dict[str, _t.Any] | None = None,
        headers: dict[str, str] | None = None,
    ) -> Response:
        return HttpError(
            status, message, code=code, details=details, headers=headers
        ).to_response()


# ---------------------------------------------------------------------------
# Typed parameter coercion & JSON request validation helpers
# ---------------------------------------------------------------------------


def parse_param_int(name: str, raw: str) -> int:
    try:
        return int(raw)
    except (ValueError, TypeError) as exc:
        raise ValidationError(
            f"Parameter '{name}' must be an integer",
            details={"parameter": name, "value": raw},
        ) from exc


def parse_param_float(name: str, raw: str) -> float:
    try:
        return float(raw)
    except (ValueError, TypeError) as exc:
        raise ValidationError(
            f"Parameter '{name}' must be a number",
            details={"parameter": name, "value": raw},
        ) from exc


def parse_param_bool(name: str, raw: str) -> bool:
    low = raw.strip().lower()
    if low in ("true", "1", "yes", "on"):
        return True
    if low in ("false", "0", "no", "off"):
        return False
    raise ValidationError(
        f"Parameter '{name}' must be a boolean",
        details={"parameter": name, "value": raw},
    )


def parse_param_date(name: str, raw: str) -> datetime.date:
    try:
        return _serde.parse_date(raw)
    except (ValueError, TypeError) as exc:
        raise ValidationError(
            f"Parameter '{name}' must be an ISO-8601 date",
            details={"parameter": name, "value": raw},
        ) from exc


def parse_param_datetime(name: str, raw: str) -> datetime.datetime:
    try:
        return _serde.parse_datetime(raw)
    except (ValueError, TypeError) as exc:
        raise ValidationError(
            f"Parameter '{name}' must be an RFC 3339 date-time",
            details={"parameter": name, "value": raw},
        ) from exc


def parse_param_decimal(name: str, raw: str) -> decimal.Decimal:
    try:
        return _serde.parse_decimal(raw)
    except (ValueError, TypeError, decimal.InvalidOperation) as exc:
        raise ValidationError(
            f"Parameter '{name}' must be a decimal number",
            details={"parameter": name, "value": raw},
        ) from exc


def parse_param_enum(name: str, raw: str, enum_cls: _t.Any) -> _t.Any:
    try:
        return enum_cls.from_dict(raw)
    except (ValueError, TypeError) as exc:
        raise ValidationError(
            f"Parameter '{name}' has invalid enum value '{raw}'",
            details={"parameter": name, "value": raw},
        ) from exc


def split_delimited_values(values: list[str], delimiter: str | None) -> list[str]:
    if delimiter is None:
        return values
    out: list[str] = []
    for item in values:
        if item:
            out.extend(item.split(delimiter))
    return out


def validate_required_keys(
    obj: dict[str, _t.Any], required_keys: tuple[str, ...], model_name: str
) -> None:
    missing = [k for k in required_keys if k not in obj]
    if missing:
        raise ValidationError(
            f"Missing required field(s) for {model_name}: {', '.join(missing)}",
            details={"model": model_name, "missing": missing},
        )


def decode_json_request(
    req: Request,
    *,
    required: bool,
    decoder: _t.Callable[[_t.Any], _t.Any] | None = None,
) -> _t.Any:
    if not req.body:
        if required:
            raise ValidationError("Request body is required")
        return None
    raw = req.json()
    if decoder is None:
        return raw
    try:
        return decoder(raw)
    except HttpError:
        raise
    except (ValueError, TypeError, KeyError) as exc:
        raise ValidationError(
            f"Request body validation failed: {exc}",
            details={"reason": str(exc)},
        ) from exc


# ---------------------------------------------------------------------------
# Regex route compiler & dispatcher
# ---------------------------------------------------------------------------

_TEMPLATE_TOKEN_RE = re.compile(r"\{([^{}]+)\}")


def compile_path_template(
    template: str,
) -> tuple[re.Pattern[str], tuple[str, ...], tuple[int, int]]:
    """Compile an OpenAPI path template (e.g. ``/pets/{petId}``) into a regex pattern.

    Returns ``(compiled_regex, param_names, specificity_key)`` where ``specificity_key``
    orders static routes ahead of parameterized routes.
    """
    normalized = template if template.startswith("/") else "/" + template
    if normalized != "/" and normalized.endswith("/"):
        normalized = normalized.rstrip("/")

    param_names: list[str] = []
    parts: list[str] = ["^"]
    last = 0
    static_segments = 0
    total_segments = len([s for s in normalized.split("/") if s])

    for idx, match in enumerate(_TEMPLATE_TOKEN_RE.finditer(normalized)):
        literal = normalized[last : match.start()]
        parts.append(re.escape(literal))
        pname = match.group(1)
        param_names.append(pname)
        parts.append(f"(?P<p{idx}>[^/]+)")
        last = match.end()

    parts.append(re.escape(normalized[last:]))
    if normalized == "/":
        parts.append("$")
    else:
        parts.append("/?$")

    for seg in normalized.split("/"):
        if seg and not ("{" in seg and "}" in seg):
            static_segments += 1

    return (
        re.compile("".join(parts)),
        tuple(param_names),
        (static_segments, total_segments),
    )


@dataclasses.dataclass(frozen=True)
class Route:
    method: str
    template: str
    pattern: re.Pattern[str]
    param_names: tuple[str, ...]
    specificity: tuple[int, int]
    operation_id: str
    handler: _t.Callable[[Request], Response]


class Router:
    """Regex route table dispatching incoming requests to typed API handler adapters."""

    def __init__(self, base_path: str = "") -> None:
        bp = base_path.strip()
        if bp and not bp.startswith("/"):
            bp = "/" + bp
        if bp == "/":
            bp = ""
        self.base_path = bp.rstrip("/")
        self._routes: list[Route] = []

    @property
    def routes(self) -> tuple[Route, ...]:
        return tuple(self._routes)

    def add_route(
        self,
        method: str,
        template: str,
        operation_id: str,
        handler: _t.Callable[[Request], Response],
    ) -> None:
        full_template = f"{self.base_path}{template}" if self.base_path else template
        pattern, param_names, specificity = compile_path_template(full_template)
        self._routes.append(
            Route(
                method=method.upper(),
                template=full_template,
                pattern=pattern,
                param_names=param_names,
                specificity=specificity,
                operation_id=operation_id,
                handler=handler,
            )
        )
        # Keep more specific (static) routes ahead of parameterized routes.
        self._routes.sort(
            key=lambda r: (r.specificity[0], r.specificity[1], r.template),
            reverse=True,
        )

    def match(self, method: str, path: str) -> tuple[Route | None, dict[str, str], list[str]]:
        method_upper = method.upper()
        allowed: list[str] = []
        for route in self._routes:
            m = route.pattern.match(path)
            if m is None:
                continue
            if route.method == method_upper:
                params = {
                    name: urllib.parse.unquote(m.group(f"p{i}"))
                    for i, name in enumerate(route.param_names)
                }
                return route, params, allowed
            allowed.append(route.method)
        return None, {}, allowed

    def dispatch(self, req: Request) -> Response:
        route, path_params, allowed = self.match(req.method, req.path)
        if route is None:
            if allowed:
                return MethodNotAllowedError(req.method, allowed).to_response()
            return NotFoundError(f"No route matched {req.method} {req.path}").to_response()

        req.path_params = path_params
        token = _CURRENT_REQUEST.set(req)
        try:
            resp = route.handler(req)
            if isinstance(resp, Response):
                return resp
            return Response.json(resp)
        except HttpError as err:
            return err.to_response()
        except (ValueError, TypeError) as err:
            return ValidationError(str(err)).to_response()
        except Exception as err:  # noqa: BLE001
            return Response.error(
                500,
                f"Internal server error: {err}",
                code="internal_error",
            )
        finally:
            _CURRENT_REQUEST.reset(token)


def coerce_handler_result(
    result: _t.Any,
    *,
    default_status: int = 200,
    response_kind: str = "json",
) -> Response:
    """Convert a handler return value into a :class:`Response`."""
    if isinstance(result, Response):
        return result
    if result is None:
        if default_status == 204 or response_kind == "empty":
            return Response.no_content()
        return Response.json(None, status=default_status)
    if response_kind == "binary":
        if isinstance(result, (bytes, bytearray)):
            return Response.bytes(bytes(result), status=default_status)
        return Response.bytes(str(result).encode("utf-8"), status=default_status)
    if response_kind == "text":
        return Response.text(str(result), status=default_status)
    return Response.json(result, status=default_status)


# ---------------------------------------------------------------------------
# ThreadingHTTPServer implementation
# ---------------------------------------------------------------------------


def _parse_cookies(cookie_header: str | None) -> dict[str, str]:
    if not cookie_header:
        return {}
    jar: http.cookies.SimpleCookie = http.cookies.SimpleCookie()
    try:
        jar.load(cookie_header)
    except http.cookies.CookieError:
        return {}
    return {k: morsel.value for k, morsel in jar.items()}


class OpenApiRequestHandler(http.server.BaseHTTPRequestHandler):
    """Stdlib HTTP/1.1 request handler backed by :class:`Router`."""

    protocol_version = "HTTP/1.1"
    server: OpenApiServer  # type: ignore[assignment]

    def log_message(self, format: str, *args: _t.Any) -> None:  # noqa: A002
        if not getattr(self.server, "quiet", True):
            super().log_message(format, *args)

    def _read_body(self) -> bytes:
        transfer_encoding = (self.headers.get("Transfer-Encoding") or "").lower()
        if "chunked" in transfer_encoding:
            chunks: list[bytes] = []
            while True:
                size_line = self.rfile.readline().strip()
                if not size_line:
                    break
                size_str = size_line.split(b";", 1)[0]
                size = int(size_str, 16)
                if size == 0:
                    # Consume trailing headers/CRLF
                    while self.rfile.readline() not in (b"\r\n", b"\n", b""):
                        pass
                    break
                chunks.append(self.rfile.read(size))
                # Consume chunk trailing CRLF
                self.rfile.read(2)
            return b"".join(chunks)

        raw_len = self.headers.get("Content-Length")
        if not raw_len:
            return b""
        try:
            length = int(raw_len)
        except ValueError:
            return b""
        if length <= 0:
            return b""
        return self.rfile.read(length)

    def _handle(self, method: str) -> None:
        parsed = urllib.parse.urlsplit(self.path)
        headers = {k.lower(): v for k, v in self.headers.items()}
        query_params = urllib.parse.parse_qs(parsed.query, keep_blank_values=True)
        cookies = _parse_cookies(headers.get("cookie"))
        body = self._read_body()

        req = Request(
            method=method,
            path=parsed.path or "/",
            raw_query=parsed.query,
            path_params={},
            query_params=query_params,
            headers=headers,
            cookies=cookies,
            body=body,
        )
        resp = self.server.router.dispatch(req)

        self.send_response(resp.status)
        sent_ct = False
        sent_cl = False
        for k, v in resp.headers.items():
            kl = k.lower()
            if kl == "content-type":
                sent_ct = True
            elif kl == "content-length":
                sent_cl = True
            elif kl == "connection":
                continue
            self.send_header(k, v)

        no_body = resp.status in (204, 304) or method == "HEAD"
        if not no_body:
            if not sent_ct and resp.content_type:
                self.send_header("Content-Type", resp.content_type)
            if not sent_cl:
                self.send_header("Content-Length", str(len(resp.body)))
        self.send_header("Connection", "close")
        self.end_headers()
        if not no_body and resp.body:
            self.wfile.write(resp.body)
        self.close_connection = True

    def do_GET(self) -> None:
        self._handle("GET")

    def do_POST(self) -> None:
        self._handle("POST")

    def do_PUT(self) -> None:
        self._handle("PUT")

    def do_PATCH(self) -> None:
        self._handle("PATCH")

    def do_DELETE(self) -> None:
        self._handle("DELETE")

    def do_HEAD(self) -> None:
        self._handle("HEAD")

    def do_OPTIONS(self) -> None:
        self._handle("OPTIONS")

    def do_TRACE(self) -> None:
        self._handle("TRACE")


class OpenApiServer(http.server.ThreadingHTTPServer):
    """Multi-threaded zero-dependency Python 3.12+ HTTP server."""

    allow_reuse_address = True
    daemon_threads = True

    def __init__(
        self,
        server_address: tuple[str, int],
        router: Router,
        *,
        quiet: bool = True,
    ) -> None:
        self.router = router
        self.quiet = quiet
        super().__init__(server_address, OpenApiRequestHandler)

    @property
    def port(self) -> int:
        return int(self.server_address[1])

    @property
    def base_url(self) -> str:
        host = str(self.server_address[0])
        if host in ("0.0.0.0", ""):
            host = "127.0.0.1"
        return f"http://{host}:{self.port}"


def create_server(
    router: Router,
    *,
    host: str = "127.0.0.1",
    port: int = 0,
    quiet: bool = True,
) -> OpenApiServer:
    """Create a bound :class:`OpenApiServer` (pass ``port=0`` for an ephemeral port)."""
    return OpenApiServer((host, port), router, quiet=quiet)


def serve(
    router: Router,
    *,
    host: str = "127.0.0.1",
    port: int = 8080,
    quiet: bool = False,
) -> None:
    """Start serving requests until interrupted with Ctrl-C."""
    server = create_server(router, host=host, port=port, quiet=quiet)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
