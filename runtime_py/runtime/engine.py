"""Workflow execution engine reproducing n8n's execution semantics.

- v1 order: a node's children run depth-first, output 0 first, siblings by canvas position.
- legacy order: breadth-first.
- Multi-input nodes (Merge) wait until every connected input has data; if nothing else can run
  they run with what they have (as n8n does).
- Per node: disabled pass-through, executeOnce, retryOnFail, onError, alwaysOutputData.
"""
from __future__ import annotations

import asyncio
import datetime as _dt
import logging
import uuid
from collections import deque
from dataclasses import dataclass, field
from typing import Any, Awaitable, Callable, Optional

from .context import ExprContext, utc_now
from .items import Item, from_dicts
from .jsvalues import U, to_json_value
from .params import E, T, ConfigError, Opaque, Secret

log = logging.getLogger("n8n2py")


class WorkflowError(Exception):
    def __init__(self, node: str, error: BaseException) -> None:
        super().__init__(f"node '{node}' failed: {error}")
        self.node, self.error = node, error


@dataclass
class NodeSpec:
    id: str
    name: str
    type: str
    version: float
    run: Callable[["NodeContext", list[list[Item]]], Awaitable[list[list[Item]]]]
    outputs: list[str]
    inputs: int = 1
    disabled: bool = False
    execute_once: bool = False
    always_output_data: bool = False
    on_error: str = "stop_workflow"
    retry: dict[str, Any] = field(default_factory=lambda: {"enabled": False, "max_tries": 3, "wait_ms": 1000})
    credentials: list[str] = field(default_factory=list)
    position: tuple[float, float] = (0.0, 0.0)
    params: Any = None  # the node's compiled PARAMS (used for AI sub-nodes)


@dataclass
class Workflow:
    nodes: dict[str, NodeSpec]
    edges: list[tuple[str, int, str, int]]
    execution_order: str = "v1"
    meta: dict[str, Any] = field(default_factory=dict)
    # AI sub-connections: parent id → kind (ai_languageModel, ai_tool, ...) → sub-node ids.
    attachments: dict[str, dict[str, list[str]]] = field(default_factory=dict)

    def __post_init__(self) -> None:
        self.by_name = {n.name: n for n in self.nodes.values()}
        self.children: dict[tuple[str, int], list[tuple[str, int]]] = {}
        for s, o, d, i in self.edges:
            self.children.setdefault((s, o), []).append((d, i))
        for k, v in self.children.items():
            v.sort(key=lambda t: (self.nodes[t[0]].position[1], self.nodes[t[0]].position[0]))
        self.connected_inputs: dict[str, set[int]] = {}
        for _, _, d, i in self.edges:
            self.connected_inputs.setdefault(d, set()).add(i)


@dataclass
class Result:
    last_node: Optional[str]
    outputs: dict[str, list[list[list[Item]]]]
    executed: list[str]
    error: Optional[WorkflowError] = None

    def items(self, node_id: str, output: int = 0, run: int = -1) -> list[dict[str, Any]]:
        """Output items (`{"json": ...}`) of a node as plain JSON."""
        runs = self.outputs.get(node_id) or []
        if not runs:
            return []
        outs = runs[run]
        return [to_json_value(i.to_dict()) for i in (outs[output] if output < len(outs) else [])]

    def last_items(self) -> list[dict[str, Any]]:
        if not self.last_node:
            return []
        runs = self.outputs[self.last_node][-1]
        first = next((o for o in runs if o), [])
        return [to_json_value(i.to_dict()) for i in first]


class Execution:
    def __init__(self, workflow: Workflow, *, mode: str = "manual", now: Optional[Callable[[], _dt.datetime]] = None,
                 sleep: Optional[Callable[[float], Awaitable[None]]] = None, http: Any = None) -> None:
        self.workflow = workflow
        self.mode = mode
        self.id = uuid.uuid4().hex[:12]
        self.now = now or utc_now
        self.sleep = sleep or asyncio.sleep
        self.http = http  # optional httpx transport (tests inject a mock)
        self.outputs: dict[str, list[list[list[Item]]]] = {}  # keyed by node *name*
        self.state: dict[str, dict[str, Any]] = {}
        # Respond to Webhook: the first response a Respond node produces. A webhook server waiting
        # for it sets `responder` (a future) to answer the caller while the workflow goes on.
        self.response: Optional[dict[str, Any]] = None
        self.responder: Optional[asyncio.Future] = None

    def respond(self, response: dict[str, Any]) -> None:
        """Record the webhook response; only the first one counts, as in n8n."""
        if self.response is not None:
            return
        self.response = response
        if self.responder is not None and not self.responder.done():
            self.responder.set_result(response)

    async def run(self, trigger: str, items: Optional[list[Any]] = None) -> Result:
        wf = self.workflow
        start = wf.nodes[trigger]
        first = from_dicts(items if items is not None else [{}], start.name)
        executed: list[str] = []
        last: Optional[str] = None
        stack: deque[tuple[str, dict[int, list[Item]]]] = deque()
        waiting: dict[str, dict[int, list[Item]]] = {}
        v1 = wf.execution_order == "v1"
        # The trigger "runs" by emitting its items.
        await self._record(start, [first])
        executed.append(start.id)
        last = start.id
        self._schedule(start.id, [first], stack, waiting, v1)
        try:
            while stack or waiting:
                if stack:
                    node_id, inputs = stack.pop() if v1 else stack.popleft()
                else:
                    node_id = next(iter(waiting))
                    inputs = waiting.pop(node_id)
                spec = wf.nodes[node_id]
                outs = await self._run_node(spec, inputs)
                executed.append(node_id)
                last = node_id
                self._schedule(node_id, outs, stack, waiting, v1)
        except WorkflowError as e:
            return Result(last, self._by_id(), executed, e)
        return Result(last, self._by_id(), executed)

    def _by_id(self) -> dict[str, list[list[list[Item]]]]:
        return {n.id: self.outputs[n.name] for n in self.workflow.nodes.values() if n.name in self.outputs}

    def _schedule(self, node_id: str, outs: list[list[Item]], stack: deque, waiting: dict, v1: bool) -> None:
        wf = self.workflow
        ready: list[tuple[str, dict[int, list[Item]]]] = []
        for port, items in enumerate(outs):
            if not items:
                continue
            for dst, inp in wf.children.get((node_id, port), []):
                need = wf.connected_inputs.get(dst, {0})
                if len(need) > 1:
                    w = waiting.setdefault(dst, {})
                    w[inp] = w.get(inp, []) + items
                    if need <= set(w):
                        ready.append((dst, waiting.pop(dst)))
                else:
                    ready.append((dst, {inp: items}))
        if v1:
            for r in reversed(ready):
                stack.append(r)
        else:
            stack.extend(ready)

    async def _record(self, spec: NodeSpec, outs: list[list[Item]]) -> None:
        for items in outs:
            for it in items:
                it.node = spec.name
        self.outputs.setdefault(spec.name, []).append(outs)

    async def _run_node(self, spec: NodeSpec, inputs: dict[int, list[Item]]) -> list[list[Item]]:
        n_in = max(spec.inputs, (max(inputs) + 1) if inputs else 1)
        ins = [list(inputs.get(i, [])) for i in range(n_in)]
        log.info("run %s", spec.name)
        if spec.disabled:
            outs: list[list[Item]] = [[Item(i.json, i.binary, spec.name, i) for i in ins[0]]] + [[] for _ in spec.outputs[1:]]
            await self._record(spec, outs)
            return outs
        if spec.execute_once:
            ins = [x[:1] for x in ins]
        ctx = NodeContext(self, spec, ins)
        attempts = spec.retry["max_tries"] if spec.retry.get("enabled") else 1
        attempts = max(1, min(int(attempts), 5))  # n8n caps maxTries at 5
        err: Optional[BaseException] = None
        outs = []
        for attempt in range(attempts):
            try:
                outs = await spec.run(ctx, ins)
                err = None
                break
            except ConfigError:
                raise
            except Exception as e:  # noqa: BLE001 - node errors are data for onError handling
                err = e
                log.warning("node %s attempt %d failed: %s", spec.name, attempt + 1, e)
                if attempt + 1 < attempts:
                    await self.sleep(min(spec.retry.get("wait_ms", 1000), 5000) / 1000)
        if err is not None:
            if spec.on_error == "stop_workflow":
                raise WorkflowError(spec.name, err)
            src = ins[0] or [None]
            err_items = [Item({"error": str(err)}, None, spec.name, i) for i in src]
            outs = [[] for _ in spec.outputs]
            if spec.on_error == "continue_error_output":
                outs[-1] = [Item({**(i.json if i else {}), "error": str(err)}, None, spec.name, i) for i in src]
            else:
                outs[0] = err_items
        while len(outs) < len(spec.outputs):
            outs.append([])
        if spec.always_output_data and not any(outs):
            outs[0] = [Item({}, None, spec.name, ins[0][0] if ins and ins[0] else None)]
        await self._record(spec, outs)
        return outs


class NodeContext:
    """What a node implementation sees."""

    def __init__(self, ex: Execution, spec: NodeSpec, inputs: list[list[Item]]) -> None:
        self.ex, self.spec, self.inputs = ex, spec, inputs

    @property
    def state(self) -> dict[str, Any]:
        return self.ex.state.setdefault(self.spec.id, {})

    def expr_ctx(self, item: Optional[Item], index: int) -> ExprContext:
        return ExprContext(self.ex, self.spec.name, item, index, self.inputs[0] if self.inputs else [])

    def resolve(self, value: Any, item: Optional[Item] = None, index: int = 0) -> Any:
        """Evaluate a compiled parameter value for one item."""
        if isinstance(value, E):
            return value.fn(self.expr_ctx(item, index))
        if isinstance(value, T):
            return value.fn(self.expr_ctx(item, index))
        if isinstance(value, Secret):
            return value.value()
        if isinstance(value, Opaque):
            from .jsvalues import Unsupported

            raise Unsupported(f"expression {value.src!r} ({value.reason})")
        if isinstance(value, dict):
            return {k: self.resolve(v, item, index) for k, v in value.items()}
        if isinstance(value, list):
            return [self.resolve(v, item, index) for v in value]
        return value

    def param(self, params: dict[str, Any], path: str, item: Optional[Item] = None, index: int = 0, default: Any = None) -> Any:
        cur: Any = params
        for part in path.split("."):
            if not isinstance(cur, dict) or part not in cur:
                return default
            cur = cur[part]
        v = self.resolve(cur, item, index)
        return default if v is U else v

    def new_item(self, json: dict[str, Any], parent: Optional[Item], binary: Optional[dict] = None) -> Item:
        return Item(json, binary if binary is not None else (parent.binary if parent else None), self.spec.name, parent)

    def attached(self, kind: str, spec: Optional[NodeSpec] = None) -> list[NodeSpec]:
        """Enabled AI sub-nodes connected to this node (or to `spec`) with `kind`."""
        wf = self.ex.workflow
        ids = wf.attachments.get((spec or self.spec).id, {}).get(kind, [])
        return [wf.nodes[i] for i in ids if not wf.nodes[i].disabled]

    def credential(self, key: str) -> dict[str, str]:
        from .credentials import load

        return load(key)
