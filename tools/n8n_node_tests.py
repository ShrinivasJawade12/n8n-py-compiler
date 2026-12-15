"""Run n8n's own node test workflows against the n8n2py runtime.

n8n's repository keeps, next to each node, test workflows (`nodes/<Node>/test/*.json`) whose
`pinData` holds the output n8n produced for each node. This script feeds the same input through
our runtime node and compares with that pinned output. It reads n8n's files as data and never
runs n8n code. Workflows containing a node we have no runtime for are skipped, not failed.

    python tools/n8n_node_tests.py <path to n8n checkout>/packages/nodes-base/nodes/Transform
"""
from __future__ import annotations

import asyncio
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "runtime_py"))

from runtime.engine import Execution, NodeSpec, Workflow  # noqa: E402
from runtime.jsvalues import to_json_value  # noqa: E402
from runtime.nodes import data, flow, transform  # noqa: E402

RUNTIME = {
    "aggregate": transform.aggregate,
    "limit": transform.limit,
    "sort": transform.sort,
    "removeDuplicates": transform.remove_duplicates,
    "summarize": transform.summarize,
    "splitOut": data.split_out,
    "noOp": flow.noop,
}


def build(wf: dict) -> tuple[Workflow, str, list] | str:
    nodes: dict[str, NodeSpec] = {}
    trigger, start_items = None, []
    for n in wf["nodes"]:
        short = n["type"].split(".")[-1]
        params, version = n.get("parameters") or {}, float(n.get("typeVersion", 1))
        if short == "manualTrigger":
            async def trig(ctx, inputs):
                return inputs
            nodes[n["name"]] = NodeSpec(n["name"], n["name"], n["type"], version, trig, ["main"], inputs=0)
            trigger = n["name"]
        elif short == "testData":
            rows = params.get("data") or []
            rows = rows if isinstance(rows, list) else [rows]  # testData: an object is one item

            async def emit(ctx, inputs, rows=rows):
                return [[ctx.new_item(json.loads(json.dumps(r)), None) for r in rows]]
            nodes[n["name"]] = NodeSpec(n["name"], n["name"], n["type"], version, emit, ["main"])
        elif short in RUNTIME:
            fn = RUNTIME[short]

            async def run(ctx, inputs, fn=fn, params=params, version=version):
                return await fn(ctx, inputs, params, version)
            nodes[n["name"]] = NodeSpec(n["name"], n["name"], n["type"], version, run, ["main"])
        elif any(s in json.dumps(params) for s in ("={{",)):
            return f"expression parameters on '{n['name']}'"
        else:
            return f"no runtime for {short}"
    edges = []
    for src, kinds in (wf.get("connections") or {}).items():
        for out, targets in enumerate(kinds.get("main") or []):
            for t in targets or []:
                edges.append((src, out, t["node"], t.get("index", 0)))
    if trigger is None:
        return "no manual trigger"
    return Workflow(nodes, edges), trigger, start_items


def strip(items: list) -> list:
    return [to_json_value(i["json"]) for i in items]


def check(path: Path) -> tuple[str, list[str]]:
    wf = json.loads(path.read_text(encoding="utf-8"))
    built = build(wf)
    if isinstance(built, str):
        return "skip", [built]
    workflow, trigger, start = built
    res = asyncio.run(Execution(workflow).run(trigger, [{}]))
    problems = []
    for name, expected in (wf.get("pinData") or {}).items():
        if name not in workflow.nodes or workflow.nodes[name].type.endswith("testData"):
            continue
        got = strip(res.items(name)) if name in res.outputs else None
        want = [e.get("json", e) for e in expected]
        same = json.dumps(got) == json.dumps(want) if STRICT_ORDER else got == want
        if not same:
            err = f" (error: {res.error})" if res.error else ""
            problems.append(f"{name}: expected {json.dumps(want)[:300]}\n      got {json.dumps(got)[:300]}{err}")
    return ("fail" if problems else "pass"), problems


# n8n's own harness compares outputs ignoring key order, and several pinned outputs predate the
# current code's key order (e.g. Split Out "selected other fields", Summarize split keys). So key
# order is not checked by default; --strict-order shows the differences.
STRICT_ORDER = False


def main() -> int:
    global STRICT_ORDER
    STRICT_ORDER = "--strict-order" in sys.argv
    root = Path([a for a in sys.argv[1:] if not a.startswith("--")][0])
    counts = {"pass": 0, "fail": 0, "skip": 0}
    for f in sorted(root.rglob("test/*.json")):
        status, problems = check(f)
        counts[status] += 1
        print(f"{status.upper():4} {f.relative_to(root)}")
        for p in problems:
            print("     " + p)
    print(counts)
    return 1 if counts["fail"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
