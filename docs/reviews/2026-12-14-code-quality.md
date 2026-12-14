# Code-quality review (2026-12-14)

Method: an independent reviewer (not shown our conclusions) read `src/` and ran crafted inputs;
a 50,000-case mutation stress test (mutated fixtures + random expressions through every stage,
checking panics and IR round-trip); `clippy` (default + pedantic); `rustfmt`.

| # | Finding | Severity | Fix | Test |
|---|---|---|---|---|
| 1 | Stack overflow via `typeof typeof …`, `new new …`, nested template literals (depth guard bypassed) | crash | depth guard on every recursive entry (unary, `new`, template sub-parse) | `deep_nesting_is_an_error_not_a_crash` |
| 2 | IF/Filter options stored as expressions (`caseSensitive = {{!$parameter.options.ignoreCase}}` in real exports) defaulted to case-sensitive → optimizer deleted the branch n8n takes | wrong output | constant-condition folding and T001 only with literal options | `if_with_expression_options_is_not_folded` |
| 3 | Secrets in expressions (`={{ "sk-…" }}`, `=Bearer …`), numeric passwords, notes, pinned data reached IR | secret leak | lift to env refs; redact notes/pin data (IR111); validator scans free text | `secrets_in_expressions_…` |
| 4 | `-2 ** 2` accepted (JS SyntaxError) and folded | wrong output | rejected → Opaque | `js_syntax_errors_rejected` |
| 5 | `\u`, `\x`, `\b`, `\f`, `\v`, line continuations, template escapes decoded wrongly, then folded | wrong output | full escape decoder incl. surrogate pairs | `escapes`, `escapes_fold_to_correct_constant` |
| 6 | `}` inside a string inside `${…}` ended the substitution | false W030 | quote-aware scan | `escapes` |
| 7 | `a \|\| b ?? c` accepted (JS SyntaxError) | wrong output | rejected unless parenthesised | `js_syntax_errors_rejected` |
| 8 | Only string values in secret slots lifted | secret leak | numbers too | `secrets_in_expressions_…` |
| 9 | `numberOutputs: 1e12` → ~10¹² allocations | hang/OOM | ports capped at 64 (IR104) | `hostile_port_counts_are_capped` |
| 10 | Empty Edit Fields treated as identity; Set ≥3.4 may strip binary | wrong output | identity-Set elision removed | updated `redundant_operations_removed` |
| 11 | Secret env keys could collide after slugging | wrong config | unique suffixes | `colliding_secret_paths_get_distinct_keys` |
| 12 | AI sub-connection targets without `type` became main edges | wrong graph | outer connection key is authoritative | `ai_subconnections_…` |
| 13 | Unsupported `*Trigger` nodes got 1 input and could be bypassed | wrong graph | 0 inputs; triggers never removable | `unsupported_triggers_are_never_bypassed` |

After fixes: 62 tests pass; stress test 0 panics, 0 round-trip failures; clippy clean;
`rustfmt` applied (`rustfmt.toml`: width 140). Pedantic clippy remains style-only
(`#[must_use]`, doc sections).

Verified sound by the reviewer: number formatting, string comparison, `typeof`, short-circuit
folding, `bypass` fan-out/duplicate guards, retry defaults, onError mapping, Loop v3 ports,
UTF-8 handling in template splitting.

Tool: `cargo run --release --example stress` reruns the mutation stress test.
