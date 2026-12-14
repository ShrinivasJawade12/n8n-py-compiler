# ADR-011: Sandboxed validation, branch-coverage tests, secret scan, repair loop (Phase 7)

Status: accepted, 2026-12-14

## Sandbox (`src/validate/sandbox.rs`)
Generated code runs only:
1. in a temporary **working copy** (never in the user's output folder; deleted afterwards);
2. with a **scrubbed environment** (OS essentials only; no secrets, no `PYTHON*`);
3. behind an in-process **guard** (`sitecustomize`) that blocks non-loopback connections,
   DNS lookups of non-loopback names, and process creation (`subprocess`, `os.system`,
   `os.exec*`, `os.spawn*`, `os.startfile`, `fork`);
4. inside a Windows **Job Object**: 1 GiB memory per process, at most 4 processes, killed
   when the job closes or on an unhandled exception (non-Windows hosts: not applied, and the
   report says so);
5. under a **wall-clock limit** (process killed on expiry).
Tested in `tests/sandbox.rs` (network, DNS, processes, a 3 GiB allocation, a write outside
the copy, an infinite loop). The guard is not a security boundary against deliberately
hostile native code; it is defence in depth for code the compiler itself generated.

## Branch-coverage tests (`src/validate/branches.rs`)
For IF (v1 and v2+), Filter (v2+) and Switch (v1/v2 rules, v3 rules) nodes whose conditions
compare `$json.<path>` with constants, the compiler constructs inputs for each branch from
n8n's operator semantics, predicts the output with its own evaluator (independent of the
Python runtime) and emits node-level tests. A deliberately broken `>` in the runtime is
caught (mutation check). Conditions with runtime-computed options, loose type validation,
expressions other than a plain `$json` path, or mixed-type legacy comparisons are skipped.

## Placeholder inputs
When a trigger has no pinned data, the end-to-end test uses placeholder input. A JavaScript
error raised by the workflow's own code on that input is reported as *unverified* (n8n would
raise the same error), not *failed*. `Unsupported` runtime features still fail.

## Secret scan (`src/validate/secrets.rs`)
Re-reads the original export independently of the IR builder, collects every value that
looks like a credential (by parameter/header name or by value shape, including tokens
embedded in expressions), and fails the migration if any appears in a generated file. Runs
even with `--no-validate`.

## Repair loop (`src/repair/mod.rs`)
Deterministic rules, bounded by `--max-repairs` (default 2):
1. `disable_optimizations` — retry with optimizations off;
2. `stub_failing_nodes` — only with `--allow-stubs`: nodes named in the failure (traceback
   through `workflow/nodes/<module>.py` or the engine's `node '<name>' failed`) become explicit
   stubs, so the result is *partial*, never silently wrong.
A secret leak is never repaired. Every attempt (rule, trigger, change, resolved) is in the
report's `correction_history`.

## Not done
Comparison against a real n8n execution (needs a running n8n and API access); remains listed
under `not_verified` in every report.
