"""Differential test driver: Node.js (oracle) vs translated Python, per Code-node snippet.

    python compare.py <js-dir> <py-dir> [<items.json>]

Snippets are run on both sides with the same sample items. Outcomes:
  match        same JSON output, or both raised an error
  mismatch     different output, or only one side raised
  crash        the Python side raised a non-JavaScript exception (translator/runtime bug)
  unsupported  either side used something the harness or runtime does not provide
Exits non-zero when there is any mismatch or crash.
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
RUNTIME = HERE.parent.parent / "runtime_py"
DEFAULT_ITEMS = [
    {"json": {"id": 1, "name": "Alice Smith", "email": "alice@example.com", "text": "Hello World. Visit https://example.com today!",
              "amount": "12.50", "price": 19.99, "count": 3, "active": True, "tags": ["a", "b"], "date": "2024-01-15T10:30:00Z",
              "message": {"text": "hi there", "chat": {"id": 42}}, "data": {"items": [{"x": 1}, {"x": 2}]}, "status": "open",
              "title": "First post", "content": "Some *markdown* content\nwith lines", "url": "https://example.com/a?b=1"}},
    {"json": {"id": 2, "name": "Bob", "email": "BOB@EXAMPLE.ORG", "text": "", "amount": "7", "price": 5, "count": 0, "active": False,
              "tags": [], "date": "2023-12-31", "message": {"text": "/start"}, "data": {"items": []}, "status": "closed",
              "title": "Second", "content": "", "url": "http://x.org"}},
    {"json": {"id": 3, "name": "Carol", "email": None, "text": "a,b;c", "amount": None, "price": 0.1, "count": 10, "tags": ["c"],
              "date": "2024-02-29T23:59:59.999Z", "status": "open", "title": "Third", "content": "x"}},
]


def run_py(py: Path, items_file: Path) -> dict:
    try:
        p = subprocess.run([sys.executable, "-I", "-X", "utf8", str(HERE / "run_python.py"), str(RUNTIME), str(py), str(items_file)],
                           capture_output=True, text=True, timeout=20, encoding="utf-8")
        line = p.stdout.strip().splitlines()[-1] if p.stdout.strip() else ""
        return json.loads(line) if line else {"ok": False, "crash": True, "error": p.stderr.strip()[-300:]}
    except subprocess.TimeoutExpired:
        return {"ok": False, "error": "TIMEOUT"}


def main() -> int:
    js_dir, py_dir = Path(sys.argv[1]), Path(sys.argv[2])
    items_file = Path(sys.argv[3]) if len(sys.argv) > 3 else py_dir / "_items.json"
    if len(sys.argv) <= 3:
        items_file.write_text(json.dumps(DEFAULT_ITEMS), encoding="utf-8")
    node = subprocess.run(["node", str(HERE / "run_node.js"), str(js_dir), str(items_file)], capture_output=True, text=True,
                          encoding="utf-8", timeout=1800)
    if node.returncode != 0:
        print(node.stderr)
        return 2
    oracle = json.loads(node.stdout)
    pys = sorted(py_dir.glob("*.py"))
    with ThreadPoolExecutor(max_workers=os.cpu_count() or 4) as ex:
        results = dict(zip([p.stem for p in pys], ex.map(lambda p: run_py(p, items_file), pys)))
    counts: dict[str, int] = {}
    details: dict[str, list] = {"mismatch": [], "crash": []}
    for name, py in results.items():
        js = oracle.get(name)
        if js is None:
            continue
        if py.get("crash"):
            kind = "crash"
        elif js.get("unsupported") or py.get("unsupported"):
            kind = "unsupported"
        elif js["ok"] and py["ok"]:
            kind = "match" if js["value"] == py["value"] else "mismatch"
        elif not js["ok"] and not py["ok"]:
            kind = "match"
        else:
            kind = "mismatch"
        counts[kind] = counts.get(kind, 0) + 1
        if kind in details:
            details[kind].append({"name": name, "js": js, "py": py})
    print(json.dumps(counts))
    out = py_dir / "_differential.json"
    out.write_text(json.dumps(details, indent=1, ensure_ascii=False)[:5_000_000], encoding="utf-8")
    print(f"details: {out}")
    return 1 if details["mismatch"] or details["crash"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
