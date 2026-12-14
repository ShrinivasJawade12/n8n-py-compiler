# n8n2py — n8n → Python workflow compiler

Deterministic compiler written in Rust (no AI) that turns an exported n8n workflow JSON into a modular,
tested Python project. Ships as a single Windows executable `n8n2py.exe`.

```
n8n2py compile workflow.json -o out_dir [--no-opt] [--skip-pass NAME] [--allow-stubs] [--no-validate]
n8n2py analyze workflow.json [--json]      # structure, analyses, diagnostics
n8n2py ir workflow.json [-o ir.json]       # the intermediate representation
```

`compile` writes a Python project plus `migration_report.json`, then validates it (syntax,
imports, lint, generated tests) with the local Python. Status is `success`, `partial`,
`unverified`, `failed` or `blocked` (unsupported nodes; nothing generated unless `--allow-stubs`).

Generated project:
```
python main.py run [--input items.json]    # run once, print output
python main.py serve                       # webhooks (FastAPI) and schedules
python -m pytest                           # generated tests (mocked I/O, no network)
```

Supported nodes: Manual/Webhook/Schedule triggers, HTTP Request 3–4.2, IF 1–2.2, Switch 3–3.2,
Edit Fields 1–3.4, Code (`return <expression>;` only), Merge 2–3.1, Loop Over Items 3,
Split Out, Filter 2, Wait (time), No Operation. Status: **Phase 5 done** — see
`docs/implementation_plan.md`.

Dev setup:
```
cargo build
cargo test
cargo build --release   # target/release/n8n2py.exe
```
