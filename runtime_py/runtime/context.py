"""Expression evaluation context: what `$json`, `$input`, `$('Node')`, `$now`, ... resolve to."""
from __future__ import annotations

import datetime as _dt
import os
from typing import TYPE_CHECKING, Any

from .items import Item
from .jsobjects import DateTime, Namespace
from .jsvalues import U, JSError, to_num

if TYPE_CHECKING:
    from .engine import Execution


def _paired(item: Item | None, node: str) -> Item | None:
    while item is not None:
        if item.node == node:
            return item
        item = item.parent
    return None


class NodeRef:
    """`$('Node')` — another node's output."""

    def __init__(self, ex: "Execution", name: str, current: Item | None, index: int) -> None:
        if name not in ex.workflow.by_name:
            raise JSError(f"ReferenceError: No node called '{name}'")
        self.ex, self.name, self.current, self.index = ex, name, current, index

    def _items(self, output: int = 0) -> list[Item]:
        runs = self.ex.outputs.get(self.name)
        if not runs:
            raise JSError(f"Referenced node is unexecuted: '{self.name}'")
        outs = runs[-1]
        return outs[output] if output < len(outs) else []

    def _paired_item(self) -> dict[str, Any]:
        self._items()
        it = _paired(self.current, self.name)
        if it is None:
            raise JSError(f"Paired item data for item from node '{self.name}' is unavailable")
        return it.view()

    def js_get(self, k: Any) -> Any:
        if k == "item":
            return self._paired_item()
        if k == "isExecuted":
            return bool(self.ex.outputs.get(self.name))
        if k == "params":
            return {}
        return U

    def js_call(self, name: str, args: list) -> Any:
        out = int(to_num(args[0])) if len(args) > 0 and args[0] is not U else 0
        if name == "all":
            return [i.view() for i in self._items(out)]
        if name == "first":
            items = self._items(out)
            return items[0].view() if items else U
        if name == "last":
            items = self._items(out)
            return items[-1].view() if items else U
        if name == "itemMatching":
            return self._paired_item()
        raise JSError(f"TypeError: $('{self.name}').{name} is not a function")


class LegacyNodeRef:
    """`$node["Node"]` — `.json` is the item paired with the current one."""

    def __init__(self, ref: NodeRef) -> None:
        self.ref = ref

    def js_get(self, k: Any) -> Any:
        if k in ("json", "binary"):
            it = _paired(self.ref.current, self.ref.name)
            if it is None:
                items = self.ref._items()
                it = items[self.ref.index] if self.ref.index < len(items) else None
            if it is None:
                raise JSError(f"Paired item data for item from node '{self.ref.name}' is unavailable")
            return it.json if k == "json" else (it.binary or {})
        return U


class NodeMap:
    def __init__(self, c: "ExprContext") -> None:
        self.c = c

    def js_get(self, k: Any) -> Any:
        return LegacyNodeRef(NodeRef(self.c.ex, k, self.c.item, self.c.index))


class InputRef:
    """`$input` — the current node's input items."""

    def __init__(self, c: "ExprContext") -> None:
        self.c = c

    def js_get(self, k: Any) -> Any:
        if k == "item":
            return self.c.item.view() if self.c.item else U
        return U

    def js_call(self, name: str, args: list) -> Any:
        items = self.c.inputs
        if name == "all":
            return [i.view() for i in items]
        if name == "first":
            return items[0].view() if items else U
        if name == "last":
            return items[-1].view() if items else U
        raise JSError(f"TypeError: $input.{name} is not a function")


class ExprContext:
    """Passed as `c` to every compiled expression."""

    def __init__(self, ex: "Execution", node: str, item: Item | None, index: int, inputs: list[Item]) -> None:
        self.ex, self.node, self.item, self.index, self.inputs = ex, node, item, index, inputs

    @property
    def json(self) -> Any:
        return self.item.json if self.item else {}

    @property
    def binary(self) -> Any:
        return (self.item.binary or {}) if self.item else {}

    @property
    def input(self) -> InputRef:
        return InputRef(self)

    def dollar(self, name: Any) -> NodeRef:
        return NodeRef(self.ex, str(name), self.item, self.index)

    @property
    def node_map(self) -> NodeMap:
        return NodeMap(self)

    def items_fn(self, name: Any = U, output: Any = 0, run: Any = U) -> list:
        if name is U:
            return [i.view() for i in self.inputs]
        return NodeRef(self.ex, str(name), self.item, self.index).js_call("all", [output])

    @property
    def now(self) -> DateTime:
        return DateTime(self.ex.now())

    @property
    def today(self) -> DateTime:
        d = self.ex.now()
        return DateTime(d.replace(hour=0, minute=0, second=0, microsecond=0))

    @property
    def env(self) -> dict:
        return dict(os.environ)

    @property
    def vars(self) -> dict:
        return {}

    @property
    def execution(self) -> Namespace:
        return Namespace("$execution", {"id": self.ex.id, "mode": self.ex.mode, "resumeUrl": U})

    @property
    def workflow(self) -> Namespace:
        return Namespace("$workflow", {"id": self.ex.workflow.meta.get("n8n_id") or U, "name": self.ex.workflow.meta.get("name"), "active": True})

    @property
    def run_index(self) -> int:
        return len(self.ex.outputs.get(self.node, []))

    @property
    def item_index(self) -> int:
        return self.index

    @property
    def prev_node(self) -> dict:
        return {"name": self.item.node if self.item else U, "outputIndex": 0, "runIndex": 0}

    @property
    def parameter(self) -> dict:
        return {}


def utc_now() -> _dt.datetime:
    return _dt.datetime.now(_dt.timezone.utc)
