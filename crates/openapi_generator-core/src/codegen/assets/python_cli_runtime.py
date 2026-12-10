# coding: utf-8

"""
{{BANNER}}
"""

from __future__ import annotations

import argparse
import base64
from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import sys
from typing import Sequence
import urllib.error
import urllib.parse
import urllib.request


@dataclass(frozen=True)
class ParamSpec:
    wire_name: str
    flag_name: str
    location: str  # "path" | "query" | "header" | "cookie" | "form"
    value_type: str  # "string" | "integer" | "number" | "boolean"
    required: bool
    is_array: bool
    delimiter: str


@dataclass(frozen=True)
class ApiKeyScheme:
    name: str
    location: str  # "header" | "query" | "cookie"


@dataclass(frozen=True)
class CommandSpec:
    name: str
    aliases: tuple[str, ...]
    method: str
    path: str
    summary: str
    params: tuple[ParamSpec, ...]
    body_kind: str  # "" | "json" | "text" | "binary" | "form" | "multipart"
    body_content_type: str
    body_required: bool
    api_key_schemes: tuple[ApiKeyScheme, ...]


@dataclass(frozen=True)
class CliConfig:
    bin_name: str
    api_title: str
    api_version: str
    default_base_url: str
    commands: tuple[CommandSpec, ...]


class _CliExit(Exception):
    def __init__(self, status: int, message: str | None = None) -> None:
        super().__init__(message or "")
        self.status = status
        self.message = message


class _CliArgumentParser(argparse.ArgumentParser):
    def exit(self, status: int = 0, message: str | None = None) -> None:  # type: ignore[override]
        raise _CliExit(status, message)

    def error(self, message: str) -> None:  # type: ignore[override]
        raise _CliExit(2, f"error: {message}\n")


_INT_RE = re.compile(r"^[+-]?\d+$")
_RESERVED_DEST_PREFIX = "_oapi_"


def _escape_help(text: str) -> str:
    return text.replace("%", "%%")


def _add_global_flags(parser: argparse.ArgumentParser, prefix: str, default_base_url: str) -> None:
    parser.add_argument(
        "--base-url",
        dest=f"{prefix}base_url",
        default=None,
        metavar="URL",
        help=_escape_help(
            f"Target API base URL (default: {default_base_url}, env: OPENAPI_BASE_URL)"
        ),
    )
    parser.add_argument(
        "--bearer-token",
        dest=f"{prefix}bearer_token",
        default=None,
        metavar="TOKEN",
        help="Bearer auth token (env: OPENAPI_BEARER_TOKEN)",
    )
    parser.add_argument(
        "--basic-auth",
        dest=f"{prefix}basic_auth",
        default=None,
        metavar="USER:PASS",
        help="HTTP Basic credentials (env: OPENAPI_BASIC_AUTH)",
    )
    parser.add_argument(
        "--api-key",
        dest=f"{prefix}api_key",
        default=None,
        metavar="KEY",
        help="API key value (env: OPENAPI_API_KEY)",
    )
    parser.add_argument(
        "--api-key-header",
        dest=f"{prefix}api_key_header",
        default=None,
        metavar="NAME",
        help="Override API key header name (default: X-API-Key)",
    )
    parser.add_argument(
        "--header",
        dest=f"{prefix}extra_headers",
        action="append",
        default=[],
        metavar="Name: Value",
        help="Extra HTTP header (repeatable)",
    )
    parser.add_argument(
        "--timeout-ms",
        dest=f"{prefix}timeout_ms",
        default=None,
        metavar="MS",
        help="HTTP request timeout in milliseconds (default: 30000)",
    )


def _has_header_ignore_case(headers: dict[str, str], name: str) -> bool:
    target = name.lower()
    return any(k.lower() == target for k in headers)


def _validate_typed_value(flag_name: str, value_type: str, raw: str) -> None:
    trimmed = raw.strip()
    if value_type == "integer":
        if not _INT_RE.match(trimmed):
            raise ValueError(f"invalid integer value {raw!r} for {flag_name}")
    elif value_type == "number":
        if not trimmed:
            raise ValueError(f"invalid number value {raw!r} for {flag_name}")
        try:
            num = float(trimmed)
        except ValueError as exc:
            raise ValueError(f"invalid number value {raw!r} for {flag_name}") from exc
        if num != num or num in (float("inf"), float("-inf")):
            raise ValueError(f"invalid number value {raw!r} for {flag_name}")
    elif value_type == "boolean":
        if trimmed.lower() not in ("true", "false", "1", "0"):
            raise ValueError(f"invalid boolean value {raw!r} for {flag_name}")


def format_body(raw: str) -> str:
    trimmed = raw.strip()
    if not trimmed:
        return ""
    try:
        parsed = json.loads(trimmed)
    except ValueError:
        return trimmed
    return json.dumps(parsed, indent=2, ensure_ascii=False)


def _load_body(body_json: str | None, body_file: str | None) -> tuple[bytes, bool]:
    if body_json is not None:
        if body_json == "-":
            return sys.stdin.read().encode("utf-8"), True
        return body_json.encode("utf-8"), True
    if body_file is not None:
        try:
            return Path(body_file).read_bytes(), True
        except OSError as exc:
            raise ValueError(f"failed to read --body-file {body_file!r}: {exc}") from exc
    return b"", False


def build_parser(config: CliConfig) -> _CliArgumentParser:
    root = _CliArgumentParser(
        prog=config.bin_name,
        description=_escape_help(
            f"{config.api_title} ({config.api_version}) — Zero-Dependency Python 3.12+ CLI Client"
        ),
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    _add_global_flags(root, "_root_", config.default_base_url)

    subparsers = root.add_subparsers(
        dest="_subcommand",
        title="subcommands",
        metavar="<SUBCOMMAND>",
    )

    p_list = subparsers.add_parser(
        "list-commands",
        help="List all available subcommands",
    )
    p_list.set_defaults(_builtin="list-commands")

    p_ver = subparsers.add_parser(
        "version",
        help="Print API version",
    )
    p_ver.set_defaults(_builtin="version")

    p_help = subparsers.add_parser(
        "help",
        help="Print root help information",
    )
    p_help.set_defaults(_builtin="help")

    for cmd in config.commands:
        help_line = f"{cmd.method} {cmd.path}"
        if cmd.summary and cmd.summary != help_line:
            help_line = f"{help_line} — {cmd.summary}"
        sub = subparsers.add_parser(
            cmd.name,
            aliases=list(cmd.aliases),
            help=_escape_help(help_line),
            description=_escape_help(f"{cmd.name} ({cmd.method} {cmd.path})\n{cmd.summary}"),
            formatter_class=argparse.RawDescriptionHelpFormatter,
        )
        _add_global_flags(sub, "_sub_", config.default_base_url)
        for idx, p in enumerate(cmd.params):
            req_txt = "required" if p.required else "optional"
            sub.add_argument(
                p.flag_name,
                dest=f"{_RESERVED_DEST_PREFIX}p_{idx}",
                action="append",
                default=[],
                metavar=p.value_type.upper(),
                help=_escape_help(
                    f"({req_txt}, {p.location}: {p.wire_name}, type: {p.value_type})"
                ),
            )
        sub.add_argument(
            "--body-json",
            dest="_body_json",
            default=None,
            metavar="JSON|-",
            help="Inline JSON request body (or '-' to read stdin)",
        )
        sub.add_argument(
            "--body-file",
            dest="_body_file",
            default=None,
            metavar="PATH",
            help="Path to file containing the request body",
        )
        sub.set_defaults(_cmd=cmd, _builtin=None)

    return root


def _parse_extra_headers(raw_headers: Sequence[str]) -> dict[str, str]:
    out: dict[str, str] = {}
    for raw in raw_headers:
        if ":" not in raw:
            raise ValueError(f"invalid --header {raw!r}: expected Name: Value")
        k, v = raw.split(":", 1)
        k = k.strip()
        if not k:
            raise ValueError(f"invalid --header {raw!r}: empty header name")
        out[k] = v.strip()
    return out


def _execute_command(config: CliConfig, cmd: CommandSpec, ns: argparse.Namespace) -> int:
    env_base = os.environ.get("OPENAPI_BASE_URL", "").strip()
    base_url = (
        getattr(ns, "_sub_base_url", None)
        or getattr(ns, "_root_base_url", None)
        or env_base
        or config.default_base_url
        or "http://127.0.0.1:8080"
    ).strip().rstrip("/")
    if not base_url:
        base_url = "http://127.0.0.1:8080"

    bearer_token = (
        getattr(ns, "_sub_bearer_token", None)
        or getattr(ns, "_root_bearer_token", None)
        or os.environ.get("OPENAPI_BEARER_TOKEN", "")
    )
    basic_auth = (
        getattr(ns, "_sub_basic_auth", None)
        or getattr(ns, "_root_basic_auth", None)
        or os.environ.get("OPENAPI_BASIC_AUTH", "")
    )
    api_key = (
        getattr(ns, "_sub_api_key", None)
        or getattr(ns, "_root_api_key", None)
        or os.environ.get("OPENAPI_API_KEY", "")
    )
    api_key_header_override = (
        getattr(ns, "_sub_api_key_header", None)
        or getattr(ns, "_root_api_key_header", None)
        or os.environ.get("OPENAPI_API_KEY_HEADER", "")
    )

    raw_timeout = (
        getattr(ns, "_sub_timeout_ms", None)
        or getattr(ns, "_root_timeout_ms", None)
        or "30000"
    )
    try:
        timeout_ms = int(str(raw_timeout).strip())
        if timeout_ms <= 0:
            raise ValueError("timeout must be positive")
    except ValueError:
        sys.stderr.write(f"error: invalid --timeout-ms {raw_timeout!r}\n")
        return 2

    raw_extra = list(getattr(ns, "_root_extra_headers", []) or []) + list(
        getattr(ns, "_sub_extra_headers", []) or []
    )
    try:
        headers = _parse_extra_headers(raw_extra)
    except ValueError as exc:
        sys.stderr.write(f"error: {exc}\n")
        return 2

    resolved_path = cmd.path
    query_pairs: list[tuple[str, str]] = []
    cookies: list[str] = []
    form_pairs: list[tuple[str, str]] = []

    for idx, p in enumerate(cmd.params):
        vals: list[str] = list(getattr(ns, f"{_RESERVED_DEST_PREFIX}p_{idx}", []) or [])
        for v in vals:
            try:
                _validate_typed_value(p.flag_name, p.value_type, v)
            except ValueError as exc:
                sys.stderr.write(f"error: {exc}\n")
                return 2
        if p.required and not vals:
            sys.stderr.write(f"error: missing required {p.location} parameter {p.flag_name}\n")
            return 2
        if not vals:
            continue

        if p.location == "path":
            placeholder = "{" + p.wire_name + "}"
            resolved_path = resolved_path.replace(
                placeholder, urllib.parse.quote(vals[0], safe="")
            )
        elif p.location == "query":
            if p.is_array and p.delimiter:
                query_pairs.append((p.wire_name, p.delimiter.join(vals)))
            elif p.is_array:
                for v in vals:
                    query_pairs.append((p.wire_name, v))
            else:
                query_pairs.append((p.wire_name, vals[0]))
        elif p.location == "header":
            if p.is_array:
                delim = p.delimiter if p.delimiter else ","
                headers[p.wire_name] = delim.join(vals)
            else:
                headers[p.wire_name] = vals[0]
        elif p.location == "cookie":
            cookies.append(f"{p.wire_name}={urllib.parse.quote(vals[0], safe='')}")
        elif p.location == "form":
            for v in vals:
                form_pairs.append((p.wire_name, v))

    if bearer_token and not _has_header_ignore_case(headers, "Authorization"):
        headers["Authorization"] = f"Bearer {bearer_token}"
    if basic_auth and not _has_header_ignore_case(headers, "Authorization"):
        encoded = base64.b64encode(basic_auth.encode("utf-8")).decode("ascii")
        headers["Authorization"] = f"Basic {encoded}"
    if api_key:
        if cmd.api_key_schemes:
            for scheme in cmd.api_key_schemes:
                if scheme.location == "query":
                    query_pairs.append((scheme.name, api_key))
                elif scheme.location == "cookie":
                    cookies.append(f"{scheme.name}={urllib.parse.quote(api_key, safe='')}")
                else:
                    hdr = api_key_header_override or scheme.name
                    headers[hdr] = api_key
        else:
            hdr = api_key_header_override or "X-API-Key"
            headers[hdr] = api_key

    if cookies and not _has_header_ignore_case(headers, "Cookie"):
        headers["Cookie"] = "; ".join(cookies)

    try:
        loaded_body, has_body = _load_body(
            getattr(ns, "_body_json", None),
            getattr(ns, "_body_file", None),
        )
    except ValueError as exc:
        sys.stderr.write(f"error: {exc}\n")
        return 2

    request_body: bytes | None = None
    if cmd.body_kind == "json":
        if has_body:
            try:
                json.loads(loaded_body.decode("utf-8"))
            except (UnicodeDecodeError, ValueError):
                sys.stderr.write("error: invalid --body-json payload: malformed JSON\n")
                return 2
            if not _has_header_ignore_case(headers, "Content-Type"):
                headers["Content-Type"] = cmd.body_content_type or "application/json"
            request_body = loaded_body
        elif cmd.body_required:
            sys.stderr.write(
                "error: missing required JSON request body (pass --body-json <JSON> or --body-file <PATH>)\n"
            )
            return 2
    elif cmd.body_kind in ("text", "binary"):
        if has_body:
            if not _has_header_ignore_case(headers, "Content-Type"):
                headers["Content-Type"] = cmd.body_content_type or "application/octet-stream"
            request_body = loaded_body
        elif cmd.body_required:
            sys.stderr.write(
                "error: missing required request body (pass --body-json or --body-file)\n"
            )
            return 2
    elif cmd.body_kind in ("form", "multipart"):
        if has_body:
            if not _has_header_ignore_case(headers, "Content-Type"):
                headers["Content-Type"] = (
                    cmd.body_content_type or "application/x-www-form-urlencoded"
                )
            request_body = loaded_body
        elif form_pairs:
            if not _has_header_ignore_case(headers, "Content-Type"):
                headers["Content-Type"] = "application/x-www-form-urlencoded"
            request_body = urllib.parse.urlencode(
                form_pairs, quote_via=urllib.parse.quote
            ).encode("utf-8")
        elif cmd.body_required:
            sys.stderr.write("error: missing required form body\n")
            return 2
    elif has_body:
        if not _has_header_ignore_case(headers, "Content-Type"):
            headers["Content-Type"] = "application/json"
        request_body = loaded_body

    if not resolved_path.startswith("/"):
        resolved_path = "/" + resolved_path
    target_url = base_url + resolved_path
    if query_pairs:
        qs = urllib.parse.urlencode(query_pairs, quote_via=urllib.parse.quote)
        target_url = f"{target_url}?{qs}"

    if not _has_header_ignore_case(headers, "Accept"):
        headers["Accept"] = "application/json, */*;q=0.8"
    if not _has_header_ignore_case(headers, "User-Agent"):
        headers["User-Agent"] = "openapi-generator-rs-python-cli/0.2.0"

    clean_headers: dict[str, str] = {}
    for k, v in headers.items():
        ck = k.replace("\r", "").replace("\n", "")
        cv = v.replace("\r", "").replace("\n", "")
        if ck:
            clean_headers[ck] = cv

    req = urllib.request.Request(
        url=target_url,
        data=request_body,
        headers=clean_headers,
        method=cmd.method.upper(),
    )

    timeout_s = max(0.5, float(timeout_ms) / 1000.0)
    try:
        with urllib.request.urlopen(req, timeout=timeout_s) as resp:
            status_code = getattr(resp, "status", 200)
            reason = getattr(resp, "reason", "")
            raw_bytes = resp.read()
    except urllib.error.HTTPError as exc:
        err_bytes = exc.read() if exc.fp is not None else b""
        err_text = err_bytes.decode("utf-8", errors="replace")
        formatted = format_body(err_text)
        status_line = f"HTTP {exc.code}" + (f" {exc.reason}" if exc.reason else "")
        if formatted:
            sys.stderr.write(f"{status_line}\n{formatted}\n")
        else:
            sys.stderr.write(f"{status_line}\n")
        return 1
    except urllib.error.URLError as exc:
        sys.stderr.write(f"error: HTTP request failed: {exc.reason}\n")
        return 1
    except OSError as exc:
        sys.stderr.write(f"error: HTTP request failed: {exc}\n")
        return 1

    body_text = raw_bytes.decode("utf-8", errors="replace")
    formatted = format_body(body_text)
    if status_code >= 400:
        status_line = f"HTTP {status_code}" + (f" {reason}" if reason else "")
        if formatted:
            sys.stderr.write(f"{status_line}\n{formatted}\n")
        else:
            sys.stderr.write(f"{status_line}\n")
        return 1

    if formatted:
        sys.stdout.write(formatted + "\n")
    return 0


def run_cli(config: CliConfig, argv: Sequence[str] | None = None) -> int:
    raw_args = list(sys.argv[1:] if argv is None else argv)
    parser = build_parser(config)

    if not raw_args:
        parser.print_help(sys.stdout)
        return 0

    try:
        ns = parser.parse_args(raw_args)
    except _CliExit as exc:
        if exc.message:
            stream = sys.stdout if exc.status == 0 else sys.stderr
            stream.write(exc.message)
        return exc.status

    builtin = getattr(ns, "_builtin", None)
    if builtin == "help" or getattr(ns, "_subcommand", None) is None:
        parser.print_help(sys.stdout)
        return 0
    if builtin == "version":
        sys.stdout.write(f"{config.api_title} {config.api_version}\n")
        return 0
    if builtin == "list-commands":
        for name in sorted(c.name for c in config.commands):
            sys.stdout.write(name + "\n")
        return 0

    cmd: CommandSpec | None = getattr(ns, "_cmd", None)
    if cmd is None:
        parser.print_help(sys.stdout)
        return 0

    return _execute_command(config, cmd, ns)
