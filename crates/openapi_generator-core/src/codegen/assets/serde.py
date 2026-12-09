# coding: utf-8
"""
{{BANNER}}
"""

from __future__ import annotations

import datetime as _datetime
import decimal as _decimal
import enum as _enum
import typing as _t


def parse_datetime(value: _t.Any) -> _datetime.datetime:
    """Parse an RFC 3339 timestamp (accepts a trailing ``Z`` on every Python 3 version)."""
    if isinstance(value, _datetime.datetime):
        return value
    text = str(value)
    if text.endswith("Z") or text.endswith("z"):
        text = text[:-1] + "+00:00"
    return _datetime.datetime.fromisoformat(text)


def parse_date(value: _t.Any) -> _datetime.date:
    if isinstance(value, _datetime.date):
        return value
    return _datetime.date.fromisoformat(str(value)[:10])


def parse_decimal(value: _t.Any) -> _decimal.Decimal:
    if isinstance(value, _decimal.Decimal):
        return value
    return _decimal.Decimal(str(value))


def to_jsonable(value: _t.Any) -> _t.Any:
    """Recursively convert generated models / enums / dates / decimals into JSON-compatible values."""
    if value is None or isinstance(value, (str, int, float, bool)):
        if isinstance(value, _enum.Enum):
            return value.value
        return value
    if isinstance(value, _decimal.Decimal):
        return str(value)
    if isinstance(value, _enum.Enum):
        return value.value
    to_dict = getattr(value, "to_dict", None)
    if callable(to_dict):
        return to_dict()
    if isinstance(value, _datetime.datetime):
        return value.isoformat()
    if isinstance(value, _datetime.date):
        return value.isoformat()
    if isinstance(value, (bytes, bytearray)):
        import base64

        return base64.b64encode(bytes(value)).decode("ascii")
    if isinstance(value, dict):
        return {str(k): to_jsonable(v) for k, v in value.items()}
    if isinstance(value, (list, tuple, set)):
        return [to_jsonable(v) for v in value]
    return value
