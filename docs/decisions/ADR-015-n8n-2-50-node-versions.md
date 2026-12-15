# ADR-015: Node versions up to n8n 2.50.11

Date: 2026-12-15 · Status: accepted

## Context
`tools/n8n_sync.py` showed 17 node types we already converted had newer versions in n8n 2.50.11
(20 counting three chat models the first run hid). Workflows exported from a current n8n were
blocked on them. Behaviour per version was taken from n8n's own source at tag `n8n@2.50.11`
(read as data, never executed).

## Decision
Each version is either reproduced exactly, or refused at compile time with a clear reason.
Widening a range without checking the source is not allowed.

| Node | New versions | What changed, and what we do |
|---|---|---|
| IF, Filter | 2.3, 2.4 | Filter v3: empty string/array in a number comparison is null. v4: case-insensitive regex uses the `i` flag. Implemented. |
| Switch | 3.3–3.5 | Same filter versions (3.4 → v3, 3.5 → v4). Implemented. |
| Set | 3.5 | 3.1 errors on null strings, 3.2+ keeps null; date values become ISO. Implemented. |
| Split Out | 1.1 | Destination field paths. Whole node rewritten to match n8n (see bugs below). |
| HTTP Request | 4.3–4.5 | 4.3: repeated query names form arrays with the chosen format (refused if no format is set). 4.4: credentials are not sent on cross-origin redirects (refused when n8n would send them). 4.5: formatted error details on "continue on error" items (refused). |
| Webhook | 2.2, 2.3 | Only authentication-related changes. Webhooks with **any** authentication are now refused (see security below). |
| Wait 1.3, Merge 3.3 | | Changes only affect webhook resume and SQL mode, which we don't support. |
| Schedule Trigger | 1.3, 1.4 | 1.3 rejects invalid intervals (e.g. hours outside 1–23) at compile time, as n8n refuses to activate. 1.4 misfire settings: only the default "skip" is accepted. |
| AI Agent | 3.0, 3.1 | Hitting max iterations is an error (v2 returned a text answer). "Force tool call on first iteration". Implemented. |
| LLM Chain 1.9, Memory 1.4 | | Memory 1.4 keys history per memory node. Implemented. |
| Chat Trigger | 1.4, 1.5 | Chat endpoints with authentication are refused. |
| OpenAI node | 2.0–2.3 | Text → Response via the Responses API, JSON output formats, simplified output. Images, files, tools and built-in tools are refused. |
| OpenAI chat model | 1.3 | Responses API on by default. Implemented. |
| Anthropic chat model | 1.4–1.6 | New default models; adaptive/manual thinking. Implemented. |
| Gemini chat model | 1.1, 1.2 | New default model; 1.2 stores the model as a resource locator. Implemented. |
| DeepSeek chat model | 1.1 | Default model `deepseek-flash`. Implemented. |
| Azure OpenAI chat model | 1.1 | Model family and Responses API options; only the 1.0 behaviour (OpenAI family, Chat Completions, API key) is accepted. |
| Slack | 2.4–2.7 | Message posting unchanged, but n8n appends a workflow link (see bugs). |

## Older bugs found while doing this (all fixed, with tests)
- Conditions: null values on either side of string, number and boolean comparisons did not match n8n.
- Split Out: several fields, `$binary`, missing fields and object values were wrong.
- Set: null and date values did not match n8n.
- Slack 2.1+: n8n appends "Automated with this n8n workflow" to messages unless turned off; we didn't.
  The link uses `N8N_BASE_URL` and `N8N_WORKFLOW_ID` env vars, since the migrated code has no n8n instance.
- OpenAI chat model: the default model for 1.2+ was wrong (`gpt-5-mini`).
- AI Agent v2: hitting max iterations returned an error instead of n8n's text answer.
- Gemini chat model: an export with the default model left out failed instead of using n8n's default.

## Security
The generated webhook and chat servers never checked authentication: a workflow protected in
n8n became an open endpoint after migration. The compiler now refuses any Webhook or Chat
Trigger with authentication other than "none", until authentication is implemented.

## Result
- `n8n_sync`: newer versions of supported nodes 17 → **0**.
- 600 templates: fully convertible 28 → 30.
- Earlier 30 workflows: unchanged (25 success, 3 unverified, 2 blocked as intended).
- 111 Rust tests, 79 Python tests; clippy, rustfmt, ruff clean.
