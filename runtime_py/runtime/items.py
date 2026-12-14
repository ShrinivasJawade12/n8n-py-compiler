"""n8n items: `{json, binary}` plus lineage to the input item they came from (paired item)."""
from __future__ import annotations

from typing import Any, Optional


class Item:
    __slots__ = ("json", "binary", "node", "parent")

    def __init__(self, json: dict[str, Any], binary: Optional[dict[str, Any]] = None, node: str = "", parent: "Optional[Item]" = None) -> None:
        self.json = json
        self.binary = binary
        self.node = node
        self.parent = parent

    def view(self) -> dict[str, Any]:
        """The JS object an expression sees for this item (`{json, binary}`)."""
        d: dict[str, Any] = {"json": self.json}
        if self.binary is not None:
            d["binary"] = self.binary
        return d

    def to_dict(self) -> dict[str, Any]:
        d: dict[str, Any] = {"json": self.json}
        if self.binary:
            d["binary"] = self.binary
        return d

    def __repr__(self) -> str:
        return f"Item({self.json!r})"


def from_dicts(rows: list[Any], node: str = "") -> list[Item]:
    """Accepts `[{"json": {...}}]` or plain `[{...}]`."""
    out = []
    for r in rows:
        if isinstance(r, dict) and "json" in r and isinstance(r["json"], dict):
            out.append(Item(r["json"], r.get("binary"), node))
        elif isinstance(r, dict):
            out.append(Item(r, None, node))
        else:
            raise TypeError(f"item must be an object, got {type(r).__name__}")
    return out
