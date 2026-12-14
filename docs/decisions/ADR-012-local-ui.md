# ADR-012: Local web UI served by the Rust exe (Phase 8)

Status: accepted, 2026-12-14

## Decision
`n8n2py ui` (also the default with no arguments) starts an HTTP server inside the same Rust
executable, on 127.0.0.1 (default port 8642, falls back to any free port), and opens the
browser. The UI is one embedded HTML page with plain JavaScript (`src/server/index.html`,
compiled into the exe with `include_str!`).

## Why not FastAPI + React (the brief's default)
The user chose a single, fast, Rust exe. FastAPI would need Python to run the UI; React would
need a Node build toolchain to change the UI. A `std::net` server and one page keep the exe
self-contained (no new crates) and the UI changeable with a text editor. The trade-off: no
component framework; the page is about 300 lines and has no build step.

## Behaviour
- Upload (drag-and-drop or file picker) → `POST /api/analyze`: structure, per-node status
  (converted / partial / stub / unsupported), problems, diagnostics; the graph is drawn from
  the node positions in the export.
- Options: optimizations, validation, allow stubs, repair attempts.
- `POST /api/jobs` runs the same pipeline as `n8n2py compile` in a background thread; the page
  polls `GET /api/jobs/{id}` (every 400 ms) for stage events: parse, ir, optimize, analysis,
  codegen, write, security, validate, repair, done. Polling instead of SSE: simpler, and the
  delay is invisible next to the multi-second validation step.
- Results: every validation check with detail, repair attempts, "not verified" notes, a file
  browser with code preview, and downloads (project ZIP, migration report).
- The ZIP writer is in-house (`src/zipout.rs`, stored entries, CRC-32 checked by test and
  verified with Python's `zipfile.testzip`).

## Security
- Listens on 127.0.0.1 only.
- `Host` must be `127.0.0.1:<port>` or `localhost:<port>` (blocks DNS-rebinding pages).
- POSTs with a foreign `Origin` are refused (blocks other websites from starting jobs).
- Bodies capped at 20 MB; 30 s read timeout; at most 50 jobs kept (oldest finished removed).
- Files are served only by exact name from the job's own generated-file list (no client path
  reaches the filesystem); tested with `../`, absolute and drive paths.
- Strict Content-Security-Policy, `nosniff`, `no-referrer`, `no-store`; all page rendering
  uses `textContent` (no HTML injection from workflow names or code).
- Generated code still runs only in the Phase 7 sandbox.

## Limits
Jobs live in memory; job folders are under the OS temp directory (`n8n2py-ui-<pid>`) and are
not removed when the process is killed. No authentication beyond the localhost checks: any
program running as the same user can use the API, as with any local dev server.
