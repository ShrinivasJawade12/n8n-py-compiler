"""Differential test, Python side: runs one translated Code-node snippet against sample items.

    python run_python.py <runtime-dir> <snippet.py> <items.json>   → prints a JSON result

Mirrors run_node.js: same items, `$input`, `$json`; every other n8n variable is unsupported.
"""
from __future__ import annotations

import asyncio
import copy
import importlib.util
import json
import sys

sys.path.insert(0, sys.argv[1])

from runtime import jsvalues as J  # noqa: E402
from runtime.jsvalues import U, Unsupported  # noqa: E402


class Input:
    def __init__(self, items: list) -> None:
        self.items = items

    def js_get(self, k):  # noqa: ANN001, ANN201
        return self.items[0] if k == "item" and self.items else U

    def js_call(self, name, args):  # noqa: ANN001, ANN201
        if name == "all":
            return self.items
        if name == "first":
            return self.items[0] if self.items else U
        if name == "last":
            return self.items[-1] if self.items else U
        raise Unsupported(f"$input.{name}")


class Ctx:
    def __init__(self, items: list) -> None:
        self._items = items
        self.input = Input(items)
        self.json = items[0]["json"] if items else {}
        self.binary = {}

    def items_fn(self, name=U, *_):  # noqa: ANN001, ANN201
        if name is not U:
            raise Unsupported("$items(name)")
        return self._items

    def dollar(self, name):  # noqa: ANN001, ANN201
        raise Unsupported("$()")

    def __getattr__(self, n: str):  # noqa: ANN204
        raise Unsupported(n)


def main() -> None:
    sys.stdout.reconfigure(encoding="utf-8")
    spec = importlib.util.spec_from_file_location("snippet", sys.argv[2])
    items = json.load(open(sys.argv[3], encoding="utf-8"))
    try:
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        r = asyncio.run(J.await_(mod.body(Ctx(copy.deepcopy(items)))))
        v = json.loads(json.dumps(J.to_json_value(r), default=J.to_str))
        print(json.dumps({"ok": True, "value": v}))
    except Unsupported as e:
        print(json.dumps({"ok": False, "unsupported": True, "error": str(e)}))
    except J.JSError as e:
        print(json.dumps({"ok": False, "unsupported": False, "error": str(e)}))
    except Exception as e:  # a translator/runtime bug, not a JavaScript error
        print(json.dumps({"ok": False, "unsupported": False, "crash": True, "error": f"{type(e).__name__}: {e}"}))


main()
