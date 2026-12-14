"""Compiled parameter values: constants are plain Python values; these wrap the rest."""
from __future__ import annotations

import os
from typing import Any, Callable


class ConfigError(Exception):
    """Missing secret / credential configuration."""


class E:
    """A parameter that is exactly one `{{ }}` expression (keeps its type)."""

    __slots__ = ("fn", "src")

    def __init__(self, fn: Callable[[Any], Any], src: str) -> None:
        self.fn, self.src = fn, src


class T:
    """Text with `{{ }}` substitutions (result is a string)."""

    __slots__ = ("fn", "src")

    def __init__(self, fn: Callable[[Any], Any], src: str) -> None:
        self.fn, self.src = fn, src


class Secret:
    """A literal secret lifted out of the workflow; read from the environment at runtime."""

    __slots__ = ("key",)

    def __init__(self, key: str) -> None:
        self.key = key

    def value(self) -> str:
        v = os.environ.get(self.key)
        if v is None:
            raise ConfigError(f"environment variable {self.key} is not set (see .env.example)")
        return v


class Opaque:
    """An expression outside the supported subset (only present with --allow-stubs)."""

    __slots__ = ("src", "reason")

    def __init__(self, src: str, reason: str) -> None:
        self.src, self.reason = src, reason
