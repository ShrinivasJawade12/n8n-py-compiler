# More prior art (second search, 2026-12-14)

Source: the user's ChatGPT list plus a web search (README/docs level; no third-party code run).

| Project | What it is | Idea worth adopting |
|---|---|---|
| n8n-as-code (EtienneLescot) — likely the "n8ntocode" in the ChatGPT list | n8n JSON ⇄ TypeScript classes, batch convert, strict validation | named outputs, batch conversion, strict mode, AGENTS.md in output |
| n8n Workflow SDK (official) | TypeScript builder; `validateWorkflowBuilder` | typed expression values; version-keyed node semantics; n8n's validator as a cross-check |
| Open Workflow Library (MIT) | universal workflow IR as JSON Schema; repairs as proposals | publish our IR as JSON Schema; reviewable repair proposals |
| vibe-n8n | LLM-generated workflows deployed via the n8n API | pinned-data golden tests; CI gating |
| n8nwf-lint, n8n-workflow-lint, valn8n, FlowLint, n8n Preflight | workflow linters | reliability/security lint rules with IDs (no error workflow, HTTP without retry/timeout, unauthenticated webhook, leaked secrets) |
| n8n2py.me | commercial n8n → FastAPI service | — |

Not found under the names ChatGPT gave: "n8ntocode", "n8n-compose", "n8n-workflow-to-python".

Already in n8n2py (no other project has all of these): language-neutral versioned IR,
n8n item/paired-item/execution-order semantics, JavaScript value semantics, Code-node
translator checked against Node.js, sandboxed validation, branch-coverage tests, secret
scan, rule-based repair, local UI, and now AI agents/models/tools.

## Adoption plan (ranked)
1. Golden tests from pinned data (diff generated output vs n8n's recorded node outputs). M
2. Reliability/security lint pass with rule IDs. S–M
3. IR JSON Schema published + named output ports in generated code. S
4. Batch compile a folder; resolve Execute Workflow sub-workflows across files. M
5. Strict mode (`--strict`: warnings fail) + SARIF/JSON report for CI. S
6. AGENTS.md / richer README in the generated project. S
7. Health score in the UI. S
