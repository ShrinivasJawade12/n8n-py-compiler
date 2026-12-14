"""Engine semantics: execution order, retries, error outputs, disabled nodes, loops."""
import asyncio
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from runtime.engine import Execution, NodeSpec, Workflow  # noqa: E402
from runtime.nodes import flow  # noqa: E402


async def passthrough(ctx, inputs):
    return [[ctx.new_item(i.json, i) for i in inputs[0]]]


def spec(id, run=passthrough, outputs=("main",), y=0, **kw):
    return NodeSpec(id, id.upper(), "t", 1, run, list(outputs), position=(0, y), **kw)


def trig():
    return spec("t", inputs=0)


async def nosleep(_):
    return None


def run(wf, items=None):
    return asyncio.run(Execution(wf, sleep=nosleep).run("t", items or [{}]))


def test_v1_runs_branches_depth_first_by_position():
    nodes = {n.id: n for n in [trig(), spec("a", y=0), spec("b", y=100), spec("a2")]}
    wf = Workflow(nodes, [("t", 0, "b", 0), ("t", 0, "a", 0), ("a", 0, "a2", 0)])
    assert run(wf).executed == ["t", "a", "a2", "b"]


def test_legacy_order_is_breadth_first():
    nodes = {n.id: n for n in [trig(), spec("a", y=0), spec("b", y=100), spec("a2")]}
    wf = Workflow(nodes, [("t", 0, "a", 0), ("t", 0, "b", 0), ("a", 0, "a2", 0)], execution_order="legacy")
    assert run(wf).executed == ["t", "a", "b", "a2"]


def test_retry_then_error_output():
    calls = []

    async def flaky(ctx, inputs):
        calls.append(1)
        raise RuntimeError("boom")

    nodes = {n.id: n for n in [trig(), spec("f", flaky, outputs=("main", "error"), on_error="continue_error_output",
                                                retry={"enabled": True, "max_tries": 3, "wait_ms": 10}), spec("e")]}
    r = run(Workflow(nodes, [("t", 0, "f", 0), ("f", 1, "e", 0)]))
    assert len(calls) == 3 and r.error is None
    assert r.items("e") == [{"json": {"error": "boom"}}]


def test_stop_workflow_on_error():
    async def bad(ctx, inputs):
        raise ValueError("x")

    nodes = {n.id: n for n in [trig(), spec("f", bad)]}
    r = run(Workflow(nodes, [("t", 0, "f", 0)]))
    assert r.error is not None and r.error.node == "F"


def test_disabled_node_passes_items_through():
    async def never(ctx, inputs):
        raise AssertionError("must not run")

    nodes = {n.id: n for n in [trig(), spec("d", never, disabled=True), spec("z")]}
    r = run(Workflow(nodes, [("t", 0, "d", 0), ("d", 0, "z", 0)]), [{"a": 1}])
    assert r.items("z") == [{"json": {"a": 1}}]


def test_loop_over_items_batches_then_done():
    async def loop(ctx, inputs):
        return await flow.loop(ctx, inputs, {"batchSize": 2}, 3)

    nodes = {n.id: n for n in [trig(), spec("l", loop, outputs=("done", "loop")), spec("body"), spec("after")]}
    wf = Workflow(nodes, [("t", 0, "l", 0), ("l", 1, "body", 0), ("body", 0, "l", 0), ("l", 0, "after", 0)])
    r = run(wf, [{"n": i} for i in range(5)])
    assert r.error is None
    assert [x["json"]["n"] for x in r.items("after")] == [0, 1, 2, 3, 4]
    assert r.executed.count("body") == 3


def test_paired_item_lineage():
    from runtime.context import NodeRef

    async def check(ctx, inputs):
        out = []
        for i, it in enumerate(inputs[0]):
            ref = NodeRef(ctx.ex, "A", it, i)
            out.append(ctx.new_item({"orig": ref.js_get("item")["json"]["n"]}, it))
        return [out]

    nodes = {n.id: n for n in [trig(), spec("a"), spec("c", check)]}
    r = run(Workflow(nodes, [("t", 0, "a", 0), ("a", 0, "c", 0)]), [{"n": 1}, {"n": 2}])
    assert r.items("c") == [{"json": {"orig": 1}}, {"json": {"orig": 2}}]
