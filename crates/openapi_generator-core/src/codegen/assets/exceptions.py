# coding: utf-8
"""
{{BANNER}}
"""

from __future__ import annotations

import typing as _t


class ApiException(Exception):
    """Raised for every non-2xx HTTP response.

    ``model`` holds the decoded error model when the operation declares one for the status
    code (or a ``default`` response), otherwise ``None``.
    """

    def __init__(
        self,
        status: int,
        reason: str = "",
        body: str = "",
        headers: _t.Optional[_t.Dict[str, str]] = None,
        model: _t.Any = None,
    ) -> None:
        super().__init__("({}) {}".format(status, reason))
        self.status = status
        self.reason = reason
        self.body = body
        self.headers = headers or {}
        self.model = model

    def __str__(self) -> str:
        text = "({}) Reason: {}".format(self.status, self.reason)
        if self.body:
            text += "\nHTTP response body: {}".format(self.body)
        return text
