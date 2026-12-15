"""Flow-control nodes: IF, Switch, Filter, Merge, Loop Over Items, Wait, No Operation."""
from __future__ import annotations

import datetime as _dt
import json
from typing import Any

from ..engine import NodeContext
from ..items import Item
from ..jsvalues import U, JSError, Unsupported, to_num, to_str, truthy
from .conditions import filter_matches, legacy_compare, legacy_if_matches


class StopAndError(JSError):
    """Raised by the Stop and Error node."""

Outputs = list[list[Item]]


def _pass(ctx: NodeContext, it: Item) -> Item:
    return ctx.new_item(it.json, it)


async def if_(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    true_items: list[Item] = []
    false_items: list[Item] = []
    for i, it in enumerate(inputs[0]):
        if version >= 2:
            ok = filter_matches(ctx, params.get("conditions"), it, i, params.get("options") or {})
        else:
            ok = legacy_if_matches(ctx, params, it, i)
        (true_items if ok else false_items).append(_pass(ctx, it))
    return [true_items, false_items]


async def filter_(ctx: NodeContext, inputs: Outputs, params: dict, version: float, n_outputs: int) -> Outputs:
    kept: list[Item] = []
    dropped: list[Item] = []
    for i, it in enumerate(inputs[0]):
        ok = filter_matches(ctx, params.get("conditions"), it, i, params.get("options") or {})
        (kept if ok else dropped).append(_pass(ctx, it))
    return [kept, dropped][:n_outputs] if n_outputs > 1 else [kept]


async def switch(ctx: NodeContext, inputs: Outputs, params: dict, version: float, n_outputs: int) -> Outputs:
    outs: Outputs = [[] for _ in range(n_outputs)]
    mode = ctx.param(params, "mode", default="rules")
    for i, it in enumerate(inputs[0]):
        if mode == "expression":
            idx = ctx.param(params, "output", it, i)
            n = to_num(idx)
            if not (isinstance(n, int) or (isinstance(n, float) and n.is_integer())) or not 0 <= n < n_outputs:
                raise JSError(f"The output {to_str(idx)} is not allowed. It has to be between 0 and {n_outputs - 1}!")
            outs[int(n)].append(_pass(ctx, it))
            continue
        opts = params.get("options") or {}
        all_matching = truthy(ctx.resolve(opts.get("allMatchingOutputs", False), it, i))
        fallback = ctx.resolve(opts.get("fallbackOutput", "none"), it, i)
        rules = (params.get("rules") or {}).get("values") or []
        matched = False
        for r_i, rule in enumerate(rules):
            if filter_matches(ctx, rule.get("conditions"), it, i, opts):
                outs[r_i].append(_pass(ctx, it))
                matched = True
                if not all_matching:
                    break
        if not matched:
            if fallback == "extra":
                outs[len(rules)].append(_pass(ctx, it))
            elif fallback not in ("none", None, U):
                k = int(to_num(fallback))
                if 0 <= k < n_outputs:
                    outs[k].append(_pass(ctx, it))
    return outs


async def merge(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    mode = ctx.param(params, "mode", default="append")
    ins = inputs + [[]] * max(0, 2 - len(inputs))
    if mode == "append":
        return [[_pass(ctx, it) for items in ins for it in items]]
    if version < 3:
        return await _merge_v2(ctx, ins, params, mode)
    if mode == "chooseBranch":
        which = ctx.param(params, "chooseBranchMode", default="waitForAll")
        if which != "waitForAll":
            raise Unsupported(f"Merge chooseBranchMode '{which}'")
        out = ctx.param(params, "output", default="specifiedInput")
        if out == "empty":
            return [[ctx.new_item({}, None)]]
        k = int(to_num(ctx.param(params, "useDataOfInput", default=1))) - 1
        return [[_pass(ctx, it) for it in ins[k]]]
    if mode == "combine" or mode == "combineByPosition" or mode == "combineByFields":
        by = mode if mode != "combine" else ctx.param(params, "combineBy", default="combineByFields")
        if by == "combineByPosition":
            n = max(len(ins[0]), len(ins[1]))
            inc = (params.get("options") or {}).get("includeUnpaired", False)
            n = n if truthy(ctx.resolve(inc)) else min(len(ins[0]), len(ins[1]))
            out = []
            for k in range(n):
                a = ins[0][k] if k < len(ins[0]) else None
                b = ins[1][k] if k < len(ins[1]) else None
                out.append(ctx.new_item({**(a.json if a else {}), **(b.json if b else {})}, a or b))
            return [out]
        if by == "combineAll":
            return [[ctx.new_item({**a.json, **b.json}, a) for a in ins[0] for b in ins[1]]]
        if by == "combineByFields":
            fields = _match_fields(ctx, params)
            join = ctx.param(params, "joinMode", default="keepMatches")
            out_from = ctx.param(params, "outputDataFrom", default="both")
            if join != "keepMatches" or out_from != "both":
                raise Unsupported(f"Merge joinMode '{join}' / outputDataFrom '{out_from}'")
            out = []
            for a in ins[0]:
                for b in ins[1]:
                    if all(a.json.get(f1, U) == b.json.get(f2, U) and a.json.get(f1, U) is not U for f1, f2 in fields):
                        out.append(ctx.new_item({**a.json, **b.json}, a))
            return [out]
    raise Unsupported(f"Merge mode '{mode}' (version {version})")


async def _merge_v2(ctx: NodeContext, ins: Outputs, params: dict, mode: str) -> Outputs:
    """Merge v2 / v2.1: combine (mergeByFields | mergeByPosition | multiplex) and chooseBranch."""
    if mode == "chooseBranch":
        out = ctx.param(params, "output", default="input1")
        if out == "empty":
            return [[ctx.new_item({}, None)]]
        return [[_pass(ctx, it) for it in (ins[0] if out == "input1" else ins[1])]]
    if mode != "combine":
        raise Unsupported(f"Merge v2 mode '{mode}'")
    how = ctx.param(params, "combinationMode", default="mergeByFields")
    by = {"mergeByFields": "combineByFields", "mergeByPosition": "combineByPosition", "multiplex": "combineAll"}.get(how)
    if by is None:
        raise Unsupported(f"Merge v2 combination mode '{how}'")
    v3 = dict(params, mode=by, advanced=True)
    return await merge(ctx, ins, v3, 3)


def _match_fields(ctx: NodeContext, params: dict) -> list[tuple[str, str]]:
    adv = ctx.param(params, "advanced", default=False)
    if not truthy(adv):
        s = ctx.param(params, "fieldsToMatchString", default="")
        names = [x.strip() for x in to_str(s).split(",") if x.strip()]
        return [(n, n) for n in names]
    rows = (params.get("mergeByFields") or {}).get("values") or []
    return [(to_str(ctx.resolve(r.get("field1"))), to_str(ctx.resolve(r.get("field2")))) for r in rows]


async def loop(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    """Loop Over Items (Split in Batches v3): outputs [done, loop]."""
    st = ctx.state
    size = int(to_num(ctx.param(params, "batchSize", default=1)))
    if size < 1:
        raise JSError("Batch size must be at least 1")
    reset = truthy(ctx.param(params, "options.reset", default=False))
    if not st.get("active") or reset:
        st.update(active=True, remaining=list(inputs[0]), processed=[])
    else:
        st["processed"].extend(inputs[0])
    if st["remaining"]:
        batch, st["remaining"] = st["remaining"][:size], st["remaining"][size:]
        return [[], [_pass(ctx, it) for it in batch]]
    done = [_pass(ctx, it) for it in st["processed"]]
    st.clear()
    return [done, []]


async def wait(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    resume = ctx.param(params, "resume", default="timeInterval")
    if resume == "timeInterval":
        amount = to_num(ctx.param(params, "amount", default=1))
        unit = ctx.param(params, "unit", default="hours")
        mult = {"seconds": 1, "minutes": 60, "hours": 3600, "days": 86400}.get(unit)
        if mult is None:
            raise Unsupported(f"Wait unit '{unit}'")
        await ctx.ex.sleep(max(0.0, float(amount) * mult))
    elif resume == "specificTime":
        when = ctx.param(params, "dateTime")
        target = _dt.datetime.fromisoformat(to_str(when).replace("Z", "+00:00"))
        if target.tzinfo is None:
            target = target.replace(tzinfo=_dt.timezone.utc)
        delay = (target - ctx.ex.now()).total_seconds()
        await ctx.ex.sleep(max(0.0, delay))
    else:
        raise Unsupported(f"Wait resume mode '{resume}' (needs an external resume event)")
    return [[_pass(ctx, it) for it in inputs[0]]]


async def noop(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    return [[_pass(ctx, it) for it in inputs[0]]]


def _unused(*_: Any) -> None:
    return None


async def merge_v1(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    """Merge v1 (legacy modes)."""
    mode = ctx.param(params, "mode", default="append")
    a, b = (inputs + [[], []])[:2]
    if mode == "append":
        return [[_pass(ctx, it) for it in a + b]]
    if mode == "passThrough":
        out = ctx.param(params, "output", default="input1")
        return [[_pass(ctx, it) for it in (a if out == "input1" else b)]]
    if mode == "wait":
        return [[ctx.new_item({}, None)]]
    if mode == "multiplex":
        return [[ctx.new_item({**x.json, **y.json}, x) for x in a for y in b]]
    if mode == "mergeByIndex":
        join = ctx.param(params, "join", default="left")
        n = {"inner": min(len(a), len(b)), "left": len(a), "outer": max(len(a), len(b))}[join]
        out = []
        for k in range(n):
            x = a[k] if k < len(a) else None
            y = b[k] if k < len(b) else None
            out.append(ctx.new_item({**(x.json if x else {}), **(y.json if y else {})}, x or y))
        return [out]
    p1 = to_str(ctx.param(params, "propertyName1", default=""))
    p2 = to_str(ctx.param(params, "propertyName2", default=""))
    from .data import get_path

    def key(it: Item, p: str) -> Any:
        v = get_path(it.json, p)
        return None if v is U else json_key(v)

    keys2 = {}
    for y in b:
        k = key(y, p2)
        if k is not None:
            keys2.setdefault(k, y)
    if mode in ("keepKeyMatches", "removeKeyMatches"):
        keep = mode == "keepKeyMatches"
        return [[_pass(ctx, x) for x in a if (key(x, p1) in keys2) == keep]]
    if mode == "mergeByKey":
        overwrite = ctx.param(params, "overwrite", default="always")
        out = []
        for x in a:
            y = keys2.get(key(x, p1))
            merged = dict(x.json)
            if y is not None:
                for k2, v in y.json.items():
                    if overwrite == "always" or (overwrite == "undefined" and k2 not in merged) or (
                        overwrite == "blank" and merged.get(k2) in (None, "", U)
                    ):
                        merged[k2] = v
            out.append(ctx.new_item(merged, x))
        return [out]
    raise Unsupported(f"Merge v1 mode '{mode}'")


def json_key(v: Any) -> Any:
    import json

    return json.dumps(v, sort_keys=True) if isinstance(v, (dict, list)) else (v if not isinstance(v, float) or not v.is_integer() else int(v))


async def switch_v1(ctx: NodeContext, inputs: Outputs, params: dict, version: float, n_outputs: int) -> Outputs:
    """Switch v1: one value compared against rules; first matching rule wins."""
    outs: Outputs = [[] for _ in range(n_outputs)]
    mode = ctx.param(params, "mode", default="rules")
    for i, it in enumerate(inputs[0]):
        if mode == "expression":
            k = to_num(ctx.param(params, "output", it, i))
            if not (isinstance(k, (int, float)) and float(k).is_integer() and 0 <= k < n_outputs):
                raise JSError(f"The output {to_str(k)} is not allowed. It has to be between 0 and {n_outputs - 1}!")
            outs[int(k)].append(_pass(ctx, it))
            continue
        typ = ctx.param(params, "dataType", it, i, "number")
        value1 = ctx.param(params, "value1", it, i, U)
        matched = False
        for rule in (params.get("rules") or {}).get("rules") or []:
            op = ctx.resolve(rule.get("operation", "equal"), it, i)
            value2 = ctx.resolve(rule.get("value2", U), it, i)
            if legacy_compare(typ, op, value1, value2):
                k = int(to_num(ctx.resolve(rule.get("output", 0), it, i)))
                if not 0 <= k < n_outputs:
                    raise JSError(f"Switch rule output {k} does not exist")
                outs[k].append(_pass(ctx, it))
                matched = True
                break
        if not matched:
            fb = int(to_num(ctx.param(params, "fallbackOutput", it, i, -1)))
            if 0 <= fb < n_outputs:
                outs[fb].append(_pass(ctx, it))
    return outs


async def stop_and_error(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    first = inputs[0][0] if inputs and inputs[0] else None
    if ctx.param(params, "errorType", first, 0, "errorMessage") == "errorObject":
        obj = ctx.param(params, "errorObject", first, 0, "{}")
        if isinstance(obj, str):
            import json

            try:
                obj = json.loads(obj)
            except ValueError:
                obj = {"message": obj}
        msg = to_str(obj.get("message", "Error")) if isinstance(obj, dict) else to_str(obj)
        raise StopAndError(msg)
    raise StopAndError(to_str(ctx.param(params, "errorMessage", first, 0, "")))


# ----------------------------------------------------------------------------- Respond to Webhook
_WEBHOOK_TYPES = {"n8n-nodes-base.webhook", "n8n-nodes-base.formTrigger", "@n8n/n8n-nodes-langchain.chatTrigger", "n8n-nodes-base.wait"}


def _ancestor_types(ctx: NodeContext) -> set[str]:
    wf, seen, todo = ctx.ex.workflow, set(), [ctx.spec.id]
    while todo:
        cur = todo.pop()
        for src, _o, dst, _i in wf.edges:
            if dst == cur and src not in seen:
                seen.add(src)
                todo.append(src)
    return {wf.nodes[n].type for n in seen}  # getParentNodes lists disabled nodes too


async def respond_to_webhook(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    """n8n 2.50.11 RespondToWebhook.node.ts (parameters are read for item 0)."""
    import base64

    from .. import lodash
    from ..jsvalues import to_json_value

    items = inputs[0]
    first = items[0] if items else None

    def p(path: str, default: Any = None) -> Any:
        return to_json_value(ctx.param(params, path, first, 0, default))

    if version >= 1.1 and not (_ancestor_types(ctx) & _WEBHOOK_TYPES):
        raise JSError("No Webhook node found in the workflow")
    opts = p("options", {}) or {}
    headers: dict[str, str] = {}
    for h in ((opts.get("responseHeaders") or {}).get("entries") or []):
        headers[to_str(h.get("name")).lower()] = to_str(h.get("value"))
    status = opts.get("responseCode") or 200
    body: Any = U
    respond_with = p("respondWith", "firstIncomingItem")
    if respond_with == "json":
        raw = p("responseBody", '{\n  "myField": "value"\n}')
        if raw:
            if isinstance(raw, (dict, list)):
                body = raw
            else:
                try:
                    body = json.loads(raw)
                except ValueError as e:
                    raise JSError(f"Invalid JSON in 'Response Body' field: {e}") from e
    elif respond_with == "allIncomingItems":
        rows = [it.json for it in items]
        body = lodash.set_({}, opts["responseKey"], rows) if opts.get("responseKey") else rows
    elif respond_with == "firstIncomingItem":
        if first is None:
            raise JSError("Cannot read properties of undefined (reading 'json')")
        body = lodash.set_({}, opts["responseKey"], first.json) if opts.get("responseKey") else first.json
    elif respond_with == "text":
        body = p("responseBody", "")
    elif respond_with == "binary":
        if first is None or first.binary is None:
            raise JSError("No binary data exists on the first item!")
        if p("responseDataSource", "automatically") == "set":
            prop = p("inputFieldName", "data")
        else:
            if not first.binary:
                raise JSError("No binary data exists on the first item!")
            prop = next(iter(first.binary))
        b = first.binary.get(prop)
        if not b:
            raise JSError(f"This operation expects the node's input data to contain a binary file '{prop}', but none was found")
        body = base64.b64decode(b.get("data", ""))
        headers["content-length"] = str(len(body))
        headers.setdefault("content-type", b.get("mimeType", "application/octet-stream"))
    elif respond_with == "redirect":
        headers["location"] = to_str(p("redirectURL", ""))
        status = opts["responseCode"] if opts.get("responseCode") is not None else 307
    elif respond_with == "jwt":
        raise Unsupported("Respond to Webhook with a JWT token")
    elif respond_with != "noData":
        raise JSError(f'The Response Data option "{respond_with}" is not supported!')
    response = {"body": body, "headers": headers, "statusCode": status}
    ctx.ex.respond(response)
    passed = [_pass(ctx, it) for it in items]
    if version == 1.3 or (version >= 1.4 and p("enableResponseOutput", False)):
        shown = dict(response)
        if isinstance(body, bytes):
            shown["body"] = {"type": "Buffer", "data": list(body)}
        elif body is U:
            shown.pop("body")
        return [passed, [ctx.new_item({"response": shown}, None)]]
    return [passed]
