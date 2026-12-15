"""The lodash helpers n8n's data nodes call (`get`, `has`, `set`, `pick`, `isEqual`, `lt`) and
n8n's `flattenKeys`, with lodash's semantics rather than Python's."""
from __future__ import annotations

import re
from functools import cmp_to_key
from typing import Any, Callable

from .jsvalues import U, to_num, to_primitive

_PROP = re.compile(r"[^.[\]]+|\[(?:(-?\d+(?:\.\d+)?)|([\"'])((?:(?!\2)[^\\]|\\.)*?)\2)\]|(?=(?:\.|\[\])(?:\.|\[\]|$))")


def to_path(path: Any) -> list[str]:
    """lodash `stringToPath`."""
    if isinstance(path, list):
        return [str(p) for p in path]
    s = str(path)
    out: list[str] = []
    if s.startswith("."):
        out.append("")
    for m in _PROP.finditer(s):
        num, quote, sub = m.group(1), m.group(2), m.group(3)
        if quote:
            out.append(re.sub(r"\\(\\)?", r"\1", sub))
        elif num is not None:
            out.append(num)
        else:
            out.append(m.group(0))
    return out


def _is_key(path: Any, obj: Any) -> bool:
    """lodash `isKey`: a plain property name, or an existing literal key such as "a.b"."""
    if not isinstance(path, str):
        return True
    if not re.search(r"\.|\[(?:[^[\]]*|([\"'])(?:(?!\1)[^\\]|\\.)*?\1)\]", path):
        return True
    return isinstance(obj, dict) and path in obj


def _child(cur: Any, key: str) -> Any:
    if isinstance(cur, dict):
        return cur.get(key, U)
    if isinstance(cur, list):
        if key == "length":
            return len(cur)
        if re.fullmatch(r"\d+", key) and int(key) < len(cur):
            return cur[int(key)]
        return U
    if isinstance(cur, str):
        if key == "length":
            return len(cur)
        if re.fullmatch(r"\d+", key) and int(key) < len(cur):
            return cur[int(key)]
    return U


def get(obj: Any, path: Any) -> Any:
    """lodash `get` (U for undefined)."""
    keys = [path] if _is_key(path, obj) else to_path(path)
    cur = obj
    for k in keys:
        if cur is None or cur is U:
            return U
        cur = _child(cur, str(k))
    return cur


def has(obj: Any, path: Any) -> bool:
    """lodash `has` (own properties only)."""
    keys = [path] if _is_key(path, obj) else to_path(path)
    cur = obj
    for k in keys:
        k = str(k)
        if isinstance(cur, dict) and k in cur:
            cur = cur[k]
        elif isinstance(cur, list) and re.fullmatch(r"\d+", k) and int(k) < len(cur):
            cur = cur[int(k)]
        else:
            return False
    return True


def set_(obj: dict, path: Any, value: Any) -> dict:
    """lodash `set`: missing containers are arrays when the next key is an index."""
    keys = [path] if _is_key(path, obj) else to_path(path)
    cur: Any = obj
    for n, k in enumerate(keys):
        k = str(k)
        last = n == len(keys) - 1
        if last:
            nxt = value
        else:
            existing = _child(cur, k)
            if isinstance(existing, (dict, list)):
                cur = existing
                continue
            nxt = [] if re.fullmatch(r"\d+", str(keys[n + 1])) else {}
        if isinstance(cur, list) and re.fullmatch(r"\d+", k):
            i = int(k)
            while len(cur) <= i:
                cur.append(None)
            cur[i] = nxt
        elif isinstance(cur, dict):
            cur[k] = nxt
        else:
            return obj  # lodash silently ignores non-object containers
        cur = nxt
    return obj


def pick(obj: dict, paths: list[str]) -> dict:
    out: dict = {}
    for p in paths:
        if has(obj, p):
            set_(out, p, get(obj, p))
    return out


def is_object(v: Any) -> bool:
    """lodash `isObject`: objects and arrays."""
    return isinstance(v, (dict, list))


def flatten_keys(obj: Any, prefix: tuple[str, ...] = ()) -> dict:
    """n8n `flattenKeys`: nested object/array paths joined with dots (empty containers vanish)."""
    if not is_object(obj):
        return {".".join(prefix): obj}
    out: dict = {}
    pairs = obj.items() if isinstance(obj, dict) else ((str(i), v) for i, v in enumerate(obj))
    for k, v in pairs:
        out.update(flatten_keys(v, (*prefix, k)))
    return out


def is_equal(a: Any, b: Any) -> bool:
    """lodash `isEqual` on JSON values (booleans never equal numbers; NaN equals NaN)."""
    if isinstance(a, bool) or isinstance(b, bool):
        return type(a) is type(b) and a == b
    if isinstance(a, (int, float)) and isinstance(b, (int, float)):
        return a == b or (a != a and b != b)
    if isinstance(a, dict) and isinstance(b, dict):
        return a.keys() == b.keys() and all(is_equal(a[k], b[k]) for k in a)
    if isinstance(a, list) and isinstance(b, list):
        return len(a) == len(b) and all(is_equal(x, y) for x, y in zip(a, b))
    if a is U or b is U:
        return a is b
    return type(a) is type(b) and a == b


def lt(a: Any, b: Any) -> bool:
    """lodash `lt`: string comparison only when both are strings, otherwise `toNumber`."""
    if isinstance(a, str) and isinstance(b, str):
        return a.encode("utf-16-be") < b.encode("utf-16-be")
    x, y = to_num(to_primitive(a)), to_num(to_primitive(b))
    return x < y  # NaN compares false


def js_sort(items: list, compare: Callable[[Any, Any], int]) -> list:
    """`Array.prototype.sort` with a comparator: V8 and CPython both use a stable TimSort, so a
    consistent comparator gives the same order."""
    return sorted(items, key=cmp_to_key(compare))


def _array_index(k: str) -> bool:
    return k == "0" or (k[:1] in "123456789" and k.isdigit() and int(k) < 4294967295)


def js_object(pairs: list[tuple[str, Any]]) -> dict:
    """A JS object built from entries: integer-like keys come first in ascending order, then
    the other keys in insertion order (ECMAScript OrdinaryOwnPropertyKeys)."""
    d: dict = {}
    for k, v in pairs:
        d[k] = v
    ints = sorted((k for k in d if _array_index(k)), key=int)
    return {**{k: d[k] for k in ints}, **{k: v for k, v in d.items() if not _array_index(k)}}


class SameValueZero:
    """Key wrapper with JS `Map` / `Set` key equality: no 1 == True, NaN equals NaN,
    objects equal only themselves."""

    __slots__ = ("v", "_k")

    def __init__(self, v: Any) -> None:
        self.v = v
        if isinstance(v, (dict, list)):
            self._k: Any = ("ref", id(v))
        elif isinstance(v, bool):
            self._k = ("bool", v)
        elif isinstance(v, (int, float)):
            self._k = ("num", "nan" if v != v else float(v))
        elif v is U:
            self._k = ("undef",)
        elif v is None:
            self._k = ("null",)
        else:
            self._k = (type(v).__name__, v)

    def __hash__(self) -> int:
        return hash(self._k)

    def __eq__(self, other: object) -> bool:
        return isinstance(other, SameValueZero) and self._k == other._k
