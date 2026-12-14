#!/usr/bin/env python3
"""Self-update check: compare n8n2py's node coverage with the latest n8n release.

Any coding agent (Claude Code, Codex, Cursor, Copilot, Aider, ...) or a scheduled job runs:

    python tools/n8n_sync.py                 # latest n8n from npm
    python tools/n8n_sync.py --n8n 2.50.11   # a specific n8n version
    python tools/n8n_sync.py --survey path/to/corpus_survey.json   # rank gaps by real usage

It downloads n8n's published node descriptions (data only, never executed):
  n8n-nodes-base/dist/types/nodes.json and @n8n/n8n-nodes-langchain/dist/types/nodes.json
asks the compiler what it converts (`n8n2py coverage --json`), and writes:
  docs/n8n_sync/state.json   machine-readable snapshot (n8n version, every node's versions)
  docs/n8n_sync/GAPS.md      ranked work list for the next agent session (see AGENTS.md)

Exit codes: 0 = no change since the last sync, 10 = n8n changed (new release, node types or
versions) so there is new work, 1 = error. Standard library only.
"""
from __future__ import annotations

import argparse
import datetime as dt
import json
import shutil
import subprocess
import sys
import urllib.request
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "docs" / "n8n_sync"
CACHE = ROOT / ".n8n_sync_cache"
PACKAGES = {"n8n-nodes-base": "n8n-nodes-base", "@n8n/n8n-nodes-langchain": "@n8n/n8n-nodes-langchain"}
UA = {"User-Agent": "n8n2py-sync"}

# Weight for ranking when no usage survey is given: core building blocks first.
CORE = {"aggregate", "limit", "removeDuplicates", "sort", "summarize", "itemLists", "dateTime", "html", "markdown", "xml",
        "crypto", "compareDatasets", "renameKeys", "extractFromFile", "convertToFile", "readWriteFile", "executeWorkflow",
        "executeWorkflowTrigger", "formTrigger", "form", "respondToWebhook", "errorTrigger", "executionData", "postgres",
        "mySql", "redis", "mongoDb", "emailReadImap", "ftp", "ssh", "executeCommand", "rssFeedRead", "jwt", "n8n"}


def fetch(url: str) -> bytes:
    req = urllib.request.Request(url, headers=UA)
    with urllib.request.urlopen(req, timeout=180) as r:  # noqa: S310 - fixed https URLs
        return r.read()


def latest_n8n() -> str:
    return json.loads(fetch("https://registry.npmjs.org/n8n/latest"))["version"]


def node_descriptions(version: str) -> dict[str, list[dict]]:
    """{package: [description, ...]} for the n8n release `version`, cached on disk."""
    meta = json.loads(fetch(f"https://registry.npmjs.org/n8n/{version}"))
    out = {}
    for pkg in PACKAGES:
        pv = meta["dependencies"].get(pkg, version)
        cache = CACHE / f"{pkg.replace('/', '__')}@{pv}.json"
        if not cache.exists():
            cache.parent.mkdir(parents=True, exist_ok=True)
            cache.write_bytes(fetch(f"https://cdn.jsdelivr.net/npm/{pkg}@{pv}/dist/types/nodes.json"))
        out[pkg] = json.loads(cache.read_text(encoding="utf-8"))
    return out


def as_versions(v: Any) -> list[float]:
    return [float(x) for x in (v if isinstance(v, list) else [v]) if isinstance(x, (int, float))]


def operations(desc: dict) -> set[str]:
    ops = set()
    for p in desc.get("properties", []):
        if p.get("name") in ("operation", "resource") and isinstance(p.get("options"), list):
            ops.update(f"{p['name']}={o.get('value')}" for o in p["options"] if isinstance(o, dict))
    return ops


def n8n_catalog(descs: dict[str, list[dict]]) -> dict[str, dict]:
    nodes: dict[str, dict] = {}
    for pkg, items in descs.items():
        for d in items:
            full = f"{pkg}.{d['name']}"
            n = nodes.setdefault(full, {"display": d.get("displayName", d["name"]), "versions": set(), "group": d.get("group", []),
                                        "credentials": set(), "operations": set()})
            n["versions"].update(as_versions(d.get("version", 1)))
            n["credentials"].update(c.get("name", "") for c in d.get("credentials") or [] if isinstance(c, dict))
            n["operations"].update(operations(d))
    return {k: {**v, "versions": sorted(v["versions"]), "credentials": sorted(v["credentials"]), "operations": sorted(v["operations"])}
            for k, v in sorted(nodes.items())}


def coverage(exe: str) -> dict[str, dict]:
    raw = subprocess.run([exe, "coverage", "--json"], capture_output=True, text=True, check=True).stdout
    return {c["n8n_type"]: c for c in json.loads(raw)["nodes"]}


def find_exe(arg: str | None) -> str:
    for cand in [arg, ROOT / "target" / "release" / "n8n2py.exe", ROOT / "target" / "release" / "n8n2py",
                 ROOT / "target" / "debug" / "n8n2py.exe", ROOT / "target" / "debug" / "n8n2py", shutil.which("n8n2py")]:
        if cand and Path(cand).exists():
            return str(cand)
    raise SystemExit("n8n2py executable not found: run `cargo build --release` or pass --exe")


def usage_counts(survey: Path | None) -> dict[str, int]:
    """Templates blocked per node short type, from examples/corpus_survey.rs output."""
    if not survey or not survey.exists():
        return {}
    d = json.loads(survey.read_text(encoding="utf-8"))
    out: dict[str, int] = {}
    for b in d.get("top_blockers_by_workflows", []):
        short = b["key"].split("@", 1)[0].strip()
        if " " not in short:
            out[short] = out.get(short, 0) + b["count"]
    return out


def analyse(n8n: dict, cov: dict, usage: dict[str, int]) -> dict:
    newer, missing, partial_ops, gone = [], [], [], []
    for t, n in n8n.items():
        short = t.rsplit(".", 1)[1]
        c = cov.get(t)
        if c and c["versions"]:
            lo, hi = c["versions"]
            above = [v for v in n["versions"] if v > hi]
            below = [v for v in n["versions"] if v < lo]
            if above:
                newer.append({"type": t, "supported": [lo, hi], "n8n_versions": n["versions"], "missing_versions": above,
                              "usage": usage.get(short, 0)})
            if below:
                partial_ops.append({"type": t, "older_versions_not_supported": below})
        else:
            score = usage.get(short, 0) * 10 + (5 if short in CORE else 0) + (3 if "trigger" in n["group"] else 0)
            missing.append({"type": t, "display": n["display"], "versions": n["versions"], "credentials": n["credentials"],
                            "operations": n["operations"][:40], "usage": usage.get(short, 0), "score": score,
                            "recognised": bool(c)})
    for t in cov:
        if t not in n8n:
            gone.append(t)
    newer.sort(key=lambda x: (-x["usage"], x["type"]))
    missing.sort(key=lambda x: (-x["score"], x["type"]))
    return {"newer_versions": newer, "missing_types": missing, "older_versions": partial_ops, "not_in_n8n": gone}


def changes(prev: dict | None, n8n_version: str, n8n: dict) -> list[str]:
    if not prev:
        return ["first sync"]
    out = []
    if prev.get("n8n_version") != n8n_version:
        out.append(f"n8n {prev.get('n8n_version')} -> {n8n_version}")
    old = prev.get("nodes", {})
    for t, n in n8n.items():
        if t not in old:
            out.append(f"new node type {t} {n['versions']}")
        elif n["versions"] != old[t].get("versions"):
            out.append(f"{t}: versions {old[t].get('versions')} -> {n['versions']}")
    out.extend(f"node type removed from n8n: {t}" for t in old if t not in n8n)
    return out


def write_gaps(path: Path, n8n_version: str, n8n: dict, cov: dict, gaps: dict, changed: list[str], usage: dict) -> None:
    supported = sum(1 for c in cov.values() if c["versions"])
    L = [f"# n8n2py gap report — n8n {n8n_version}", "",
         f"Generated {dt.datetime.now(dt.timezone.utc):%Y-%m-%d %H:%M UTC} by `python tools/n8n_sync.py`. Do not edit by hand.", "",
         f"- Node types n8n ships: {len(n8n)}",
         f"- Node types n8n2py converts: {supported}",
         f"- Supported types with newer n8n versions: {len(gaps['newer_versions'])}",
         f"- Ranking: {'template usage survey' if usage else 'core nodes and triggers first (pass --survey for usage-based ranking)'}", "",
         "## Changes since the last sync", ""] + ([f"- {c}" for c in changed] or ["- none"]) + ["",
         "## 1. Newer versions of nodes we already convert (do these first: existing workflows break)", "",
         "| Node type | We support | n8n versions | Missing | Templates |", "|---|---|---|---|---|"]
    for x in gaps["newer_versions"]:
        L.append(f"| `{x['type']}` | {x['supported'][0]}–{x['supported'][1]} | {', '.join(map(fmt, x['n8n_versions']))} | "
                 f"{', '.join(map(fmt, x['missing_versions']))} | {x['usage'] or ''} |")
    L += ["", "## 2. Node types not converted yet (ranked)", "", "| # | Node type | Versions | Credentials | Templates |", "|---|---|---|---|---|"]
    for i, x in enumerate(gaps["missing_types"][:60], 1):
        L.append(f"| {i} | `{x['type']}` ({x['display']}) | {', '.join(map(fmt, x['versions']))} | {', '.join(x['credentials']) or '—'} | {x['usage'] or ''} |")
    if len(gaps["missing_types"]) > 60:
        L.append(f"| … | {len(gaps['missing_types']) - 60} more in state.json | | | |")
    if gaps["not_in_n8n"]:
        L += ["", "## 3. In our catalog but not in this n8n release (renamed or removed?)", ""] + [f"- `{t}`" for t in gaps["not_in_n8n"]]
    L += ["", "## How to work this list", "", "Follow `AGENTS.md` → *Self-update loop*. One gap per change; every change ships with tests.", ""]
    path.write_text("\n".join(L), encoding="utf-8")


def fmt(v: float) -> str:
    return str(int(v)) if v == int(v) else str(v)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--n8n", help="n8n version (default: latest on npm)")
    ap.add_argument("--exe", help="path to n8n2py executable")
    ap.add_argument("--survey", type=Path, help="corpus_survey JSON to rank gaps by real template usage")
    ap.add_argument("--out", type=Path, default=OUT)
    a = ap.parse_args()
    try:
        version = a.n8n or latest_n8n()
        n8n = n8n_catalog(node_descriptions(version))
        cov = coverage(find_exe(a.exe))
    except Exception as e:  # noqa: BLE001 - report any network/subprocess error plainly
        print(f"error: {e}", file=sys.stderr)
        return 1
    usage = usage_counts(a.survey)
    a.out.mkdir(parents=True, exist_ok=True)
    state_file = a.out / "state.json"
    prev = json.loads(state_file.read_text(encoding="utf-8")) if state_file.exists() else None
    changed = changes(prev, version, n8n)
    gaps = analyse(n8n, cov, usage)
    state = {"n8n_version": version, "synced_at": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
             "nodes": {t: {"versions": n["versions"], "credentials": n["credentials"]} for t, n in n8n.items()},
             "gaps": gaps}
    state_file.write_text(json.dumps(state, indent=1, sort_keys=True), encoding="utf-8")
    write_gaps(a.out / "GAPS.md", version, n8n, cov, gaps, changed, usage)
    print(f"n8n {version}: {len(n8n)} node types; n8n2py converts {sum(1 for c in cov.values() if c['versions'])}")
    print(f"newer versions of supported nodes: {len(gaps['newer_versions'])}; types not converted: {len(gaps['missing_types'])}")
    for c in changed[:20]:
        print("  change:", c)
    print(f"wrote {a.out / 'GAPS.md'}")
    return 0 if changed == [] else 10


if __name__ == "__main__":
    sys.exit(main())
