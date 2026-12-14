"""Switch v1, Merge v1/v2 and Stop and Error, run through the real engine."""
import asyncio
import sys
from functools import partial
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from runtime.engine import Execution, NodeSpec, Workflow  # noqa: E402
from runtime.nodes import flow  # noqa: E402


async def emit(items, ctx, inputs):
    return [[ctx.new_item(j, None) for j in items]]


def node(id, run, outputs=("main",), **kw):
    return NodeSpec(id, id, "t", 1, run, list(outputs), position=(0, 0), **kw)


async def nosleep(_):
    return None


def run_single(fn, params, items, version=1, n_out=1, **extra):
    """Trigger emitting `items` → node under test with `n_out` outputs."""
    async def under(ctx, inputs):
        return await fn(ctx, inputs, params, version, **extra)

    outs = tuple(f"o{i}" for i in range(n_out))
    # The engine feeds a trigger its start items directly, so data comes from a source node.
    nodes = {"t": node("t", partial(emit, [{}]), inputs=0), "s": node("s", partial(emit, items)), "x": node("x", under, outs)}
    edges = [("t", 0, "s", 0), ("s", 0, "x", 0)]
    r = asyncio.run(Execution(Workflow(nodes, edges), sleep=nosleep).run("t", [{}]))
    return r


def switch_outputs(r, n):
    return [[i.json for i in port] for port in r.outputs["x"][0]] if r.error is None else r.error


def test_switch_v1_rules_and_fallback():
    params = {
        "dataType": "string",
        "value1": "={{ $json.sev }}",
        "rules": {"rules": [{"operation": "equal", "value2": "critical", "output": 0}, {"value2": "warning", "output": 1}]},
        "fallbackOutput": 2,
    }
    from runtime.params import E

    params["value1"] = E(lambda c: c.json["sev"], "$json.sev")
    items = [{"sev": "critical"}, {"sev": "warning"}, {"sev": "info"}]
    r = run_single(flow.switch_v1, params, items, n_out=3, n_outputs=3)
    assert switch_outputs(r, 3) == [[{"sev": "critical"}], [{"sev": "warning"}], [{"sev": "info"}]]


def test_switch_v1_no_fallback_drops_item():
    from runtime.params import E

    params = {"dataType": "number", "value1": E(lambda c: c.json["n"], "$json.n"),
              "rules": {"rules": [{"operation": "larger", "value2": 10, "output": 0}]}}
    r = run_single(flow.switch_v1, params, [{"n": 5}, {"n": 50}], n_out=2, n_outputs=2)
    assert switch_outputs(r, 2) == [[{"n": 50}], []]


async def two_inputs(a, b, fn, params, version, ctx, inputs):
    return await fn(ctx, [[ctx.new_item(j, None) for j in a], [ctx.new_item(j, None) for j in b]], params, version)


def run_merge(fn, params, a, b, version):
    nodes = {"t": node("t", partial(emit, [{}]), inputs=0), "m": node("m", partial(two_inputs, a, b, fn, params, version))}
    r = asyncio.run(Execution(Workflow(nodes, [("t", 0, "m", 0)]), sleep=nosleep).run("t", [{}]))
    assert r.error is None, r.error
    return [i.json for i in r.outputs["m"][0][0]]


def test_merge_v1_modes():
    a, b = [{"id": 1, "x": "a1"}, {"id": 2, "x": "a2"}], [{"id": 2, "y": "b2"}, {"id": 3, "y": "b3"}]
    assert run_merge(flow.merge_v1, {"mode": "append"}, a, b, 1) == a + b
    assert run_merge(flow.merge_v1, {"mode": "passThrough", "output": "input2"}, a, b, 1) == b
    assert run_merge(flow.merge_v1, {"mode": "mergeByIndex"}, a, b, 1) == [{"id": 2, "x": "a1", "y": "b2"}, {"id": 3, "x": "a2", "y": "b3"}]
    assert run_merge(flow.merge_v1, {"mode": "mergeByIndex", "join": "inner"}, a, b[:1], 1) == [{"id": 2, "x": "a1", "y": "b2"}]
    keyed = {"propertyName1": "id", "propertyName2": "id"}
    assert run_merge(flow.merge_v1, {"mode": "keepKeyMatches", **keyed}, a, b, 1) == [{"id": 2, "x": "a2"}]
    assert run_merge(flow.merge_v1, {"mode": "removeKeyMatches", **keyed}, a, b, 1) == [{"id": 1, "x": "a1"}]
    assert run_merge(flow.merge_v1, {"mode": "mergeByKey", **keyed}, a, b, 1) == [{"id": 1, "x": "a1"}, {"id": 2, "x": "a2", "y": "b2"}]
    assert run_merge(flow.merge_v1, {"mode": "multiplex"}, a[:1], b, 1) == [{"id": 2, "x": "a1", "y": "b2"}, {"id": 3, "x": "a1", "y": "b3"}]


def test_merge_v1_merge_by_key_overwrite_blank():
    a, b = [{"id": 1, "x": ""}], [{"id": 1, "x": "filled", "y": 2}]
    keyed = {"mode": "mergeByKey", "propertyName1": "id", "propertyName2": "id"}
    assert run_merge(flow.merge_v1, {**keyed, "overwrite": "blank"}, a, b, 1) == [{"id": 1, "x": "filled", "y": 2}]
    assert run_merge(flow.merge_v1, {**keyed, "overwrite": "undefined"}, a, b, 1) == [{"id": 1, "x": "", "y": 2}]


def test_merge_v2_choose_branch():
    a, b = [{"a": 1}], [{"b": 2}]
    assert run_merge(flow.merge, {"mode": "chooseBranch", "output": "input2"}, a, b, 2) == b


def test_stop_and_error_message():
    r = run_single(flow.stop_and_error, {"errorMessage": "Form rejected"}, [{}])
    assert r.error is not None and type(r.error.error).__name__ == "StopAndError"
    assert "Form rejected" in str(r.error)


def test_stop_and_error_object():
    r = run_single(flow.stop_and_error, {"errorType": "errorObject", "errorObject": '{"message": "bad", "code": 4}'}, [{}])
    assert "bad" in str(r.error)
