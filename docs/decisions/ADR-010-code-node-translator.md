# ADR-010: Code-node JavaScript translator (Phase 6)

Status: accepted, 2026-12-14

## Context
34% of the 600 most-viewed n8n templates were blocked by Code nodes containing real
JavaScript statements; Phase 5 only handled `return <expression>;`.

## Decision
- A separate, full JavaScript lexer/parser/AST lives in `src/jsxlate/` (`lexer.rs`,
  `parser.rs`, `ast.rs`). The `{{ }}` expression parser and the IR are unchanged: Code-node
  source stays a constant string in the IR, so the IR remains target-independent.
- `translate.rs` turns the AST into Python statements (the backend's `Stmt` tree, never
  string templates). Values keep JavaScript semantics through the runtime helpers
  (`J` = `runtime.jsvalues`, `O` = `runtime.jsobjects`, built-ins in `runtime.jsbuiltins`).
- Scoping: every JS binding gets a program-unique Python name (`v_x`, `v_x_2`); nested
  functions use `nonlocal`; closures over per-iteration `let`/`const` capture by
  keyword-only default, reproducing JS per-iteration bindings. `var` and function
  declarations are hoisted.
- Every JS function becomes a Python `def`/`async def` (never `lambda`), so callbacks may
  contain statements, assignments and `await`.
- Control flow: `for(;;)` → `while` (with a flag so `continue` still runs the update),
  `for…of`/`for…in`, `do…while`, `switch` with fall-through, `try/catch/finally`,
  `throw` → `JSThrow` whose message is what n8n shows.
- Regex literals are compiled once at module level, converted to Python `re` with JS
  meaning preserved (`$`, `.`, `\d`, `\w`, named groups, `[^]`, `m`/`s`/`i`/`g`/`y` flags).
- Built-ins: Error family, mutable `Date` (UTC local time), RegExp, Set, Map, Buffer,
  Promise (`all`, `allSettled`, `resolve`, `reject`, `new Promise`), `console` → logging,
  `setTimeout` fires immediately, `structuredClone`, `atob`/`btoa`, `$if`, `$ifEmpty`.
- The Code node runs on deep copies of its input items, as n8n does.
- Strict by default: `this` (e.g. `this.helpers`), `require`, classes, generators,
  labels, getters/setters, tagged templates, `$getWorkflowStaticData`, Python Code nodes
  and unknown globals are compile errors with a reason; at runtime anything unimplemented
  raises `Unsupported`, which `catch` blocks re-raise rather than swallow.

## Verification
- 22 hand-written snippets (`tests/fixtures/code_snippets/`) covering the feature set are
  run in Node.js (test oracle only) and in the translated Python on the same items;
  `cargo test` (`tests/code_translation.rs`) requires identical JSON output or both
  erroring. Result: 22/22 match.
- Real-world corpus: 617 Code-node snippets from the 600 templates — 615 parse (2 are
  invalid JavaScript), 583 translate (94.5%) and all 583 byte-compile as Python. They are
  not executed, because they are downloaded third-party code.

## Consequences
- Local time is UTC; `toLocale*` uses the en-US format only.
- Timers never wait; a Promise must settle synchronously or via await.
- Remaining reasons a snippet is refused (32): `this.helpers` 15,
  `$getWorkflowStaticData` 7, `new` on namespaced constructors 5, `require` 3, BigInt 1,
  luxon 1.
