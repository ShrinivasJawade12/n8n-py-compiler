"""Credential providers: environment variables first, then a git-ignored credentials.json.

A credential `CRED_HTTPHEADERAUTH_ORDERS_API` with fields `name` and `value` is read from
`CRED_HTTPHEADERAUTH_ORDERS_API_NAME` / `..._VALUE`, or from credentials.json:
`{"CRED_HTTPHEADERAUTH_ORDERS_API": {"name": "...", "value": "..."}}`.
"""
from __future__ import annotations

import json
import os
from pathlib import Path

from .params import ConfigError

CREDENTIALS_FILE = Path(os.environ.get("N8N2PY_CREDENTIALS_FILE", "credentials.json"))


def load(key: str) -> dict[str, str]:
    prefix = key + "_"
    found = {k[len(prefix):].lower(): v for k, v in os.environ.items() if k.startswith(prefix)}
    if found:
        return found
    if CREDENTIALS_FILE.exists():
        data = json.loads(CREDENTIALS_FILE.read_text(encoding="utf-8"))
        if key in data:
            return {k.lower(): str(v) for k, v in data[key].items()}
    raise ConfigError(f"credential {key} is not configured (set {prefix}<FIELD> environment variables or credentials.json)")
