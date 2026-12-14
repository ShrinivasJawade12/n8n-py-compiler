# ADR-014: Service-API nodes, and a self-update loop for coding agents (2026-12-14)

## Service APIs
Google Sheets 4.0–4.7, Google Drive 3, Gmail 2.0–2.2, Telegram 1.0–1.2, Send Email (SMTP)
1.0–2.1 and Slack 1.0–2.3 compile to `runtime/nodes/services.py`, which calls each service's
public REST API with httpx (SMTP with the standard library). No vendor SDKs: fewer
dependencies, and the request each node makes is visible and testable.

- Google OAuth2: `<KEY>_ACCESSTOKEN`, or client id/secret/refresh token (refreshed and cached).
- Operations implemented: Sheets read (with filters), append, update, appendOrUpdate, delete,
  clear; Drive upload, createFromText, download (Google Docs exported to Office formats),
  delete, copy, move, share, create folder; Gmail send, reply, add/remove labels, mark
  read/unread, delete, create label; Telegram send message/photo/video/audio/document/
  animation/sticker, chat action, edit/delete message, get file, get chat; SMTP send;
  Slack post message. Anything else is rejected at compile time when constant, or raises
  `Unsupported` at runtime when computed.
- n8n's version-specific details kept: Gmail/Send Email 2.1 HTML default and n8n attribution
  footer, Telegram ≥1.1 attribution, Sheets row_number, Drive export formats.
- Generated tests: pinned data is node output, not the API's raw response, so service
  calls cannot be replayed; tests stop there and report **unverified**.
- `runtime_py/tests/test_services.py`: 13 tests against simulated APIs and a fake SMTP server.

## Self-update loop
n8n releases change node versions frequently (n8n 2.50.11: HTTP Request 4.5, IF 2.4,
AI Agent 3.1). To keep the compiler current with any coding agent:

- `n8n2py coverage [--json]` (Rust) prints what the compiler converts.
- `tools/n8n_sync.py` (stdlib Python) downloads n8n's published node descriptions for the
  latest (or a given) release — data only, cached in `.n8n_sync_cache/` — compares them with
  coverage, and writes `docs/n8n_sync/GAPS.md` (ranked work list) and `state.json`.
  Exit 10 when n8n changed since the last sync, so CI or a scheduled job can react.
- `AGENTS.md` (read by Codex, Cursor, Copilot, Aider, Gemini CLI; Claude Code via
  `CLAUDE.md`) gives the loop: sync → take the top gap → read n8n's source for that
  version → implement with tests → verify → re-sync.

Why a script plus instructions rather than automatic code generation: the compiler must stay
deterministic and must never guess a node's behaviour; an agent closes one gap at a time,
and every change is checked by the same tests as hand-written code.
