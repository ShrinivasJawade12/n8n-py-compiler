"""Split Out 1.0 / 1.1 against n8n's SplitOut.node.ts semantics."""
import asyncio
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from runtime.engine import Execution, NodeSpec, Workflow  # noqa: E402
from runtime.nodes import data  # noqa: E402


def run(params, items, version=1.0):
    async def trig(ctx, inputs):
        return inputs

    async def node(ctx, inputs):
        return await data.split_out(ctx, inputs, params, version)
    wf = Workflow({"t": NodeSpec("t", "T", "t", 1, trig, ["main"], inputs=0), "s": NodeSpec("s", "S", "s", version, node, ["main"])},
                  [("t", 0, "s", 0)])
    r = asyncio.run(Execution(wf).run("t", items))
    assert r.error is None, r.error
    return [x["json"] for x in r.items("s")]


def test_objects_merge_when_no_destination():
    assert run({"fieldToSplitOut": "rows"}, [{"rows": [{"a": 1}, {"a": 2}]}]) == [{"a": 1}, {"a": 2}]


def test_scalars_go_under_full_field_name_in_v1():
    # v1.0: the key is the literal field string, not its last segment.
    assert run({"fieldToSplitOut": "d.tags"}, [{"d": {"tags": ["x", "y"]}}]) == [{"d.tags": "x"}, {"d.tags": "y"}]


def test_v11_destination_is_a_path():
    p = {"fieldToSplitOut": "tags", "options": {"destinationFieldName": "out.tag"}}
    assert run(p, [{"tags": ["x"]}], 1.1) == [{"out": {"tag": "x"}}]
    assert run(p, [{"tags": ["x"]}], 1.0) == [{"out.tag": "x"}]
    p["options"]["disableDotNotation"] = True
    assert run(p, [{"tags": ["x"]}], 1.1) == [{"out.tag": "x"}]


def test_missing_field_yields_nothing():
    assert run({"fieldToSplitOut": "nope"}, [{"a": 1}]) == []


def test_object_value_splits_its_values_and_include_all_other_fields():
    p = {"fieldToSplitOut": "m", "include": "allOtherFields"}
    assert run(p, [{"m": {"k1": 1, "k2": 2}, "keep": True}]) == [{"keep": True, "m": 1}, {"keep": True, "m": 2}]


def test_multiple_fields_zip_by_index():
    p = {"fieldToSplitOut": "a, b"}
    assert run(p, [{"a": [1, 2], "b": ["x"]}]) == [{"a": 1, "b": "x"}, {"a": 2}]


def test_selected_other_fields():
    p = {"fieldToSplitOut": "a", "include": "selectedOtherFields", "fieldsToInclude": "id, missing"}
    assert run(p, [{"a": [1], "id": 7}]) == [{"a": 1, "id": 7}]


def run_set(assignments, version, item):
    async def trig(ctx, inputs):
        return inputs

    params = {"assignments": {"assignments": assignments}, "options": {}} if version >= 3.3 else \
        {"fields": {"values": [{"name": a["name"], "type": a["type"] + "Value", a["type"] + "Value": a["value"]} for a in assignments]}, "options": {}}

    async def node(ctx, inputs):
        return await data.set_(ctx, inputs, params, version)
    wf = Workflow({"t": NodeSpec("t", "T", "t", 1, trig, ["main"], inputs=0), "s": NodeSpec("s", "S", "s", version, node, ["main"])},
                  [("t", 0, "s", 0)])
    return asyncio.run(Execution(wf).run("t", [item]))


def test_set_null_values_by_version():
    from runtime.engine import E
    missing = E(lambda c: None, "$json.nope")
    r = run_set([{"name": "a", "value": missing, "type": "number"}], 3.4, {})
    assert r.items("s") == [{"json": {"a": None}}]
    r = run_set([{"name": "a", "value": missing, "type": "string"}], 3.1, {})
    assert r.error is not None and "expects a string" in str(r.error)


def test_set_datetime_field_is_iso():
    r = run_set([{"name": "d", "value": "2024-01-02T03:04:05Z", "type": "dateTime"}], 3.5, {})
    assert r.items("s") == [{"json": {"d": "2024-01-02T03:04:05.000Z"}}]
    r = run_set([{"name": "d", "value": "not a date", "type": "dateTime"}], 3.5, {})
    assert r.error is not None
