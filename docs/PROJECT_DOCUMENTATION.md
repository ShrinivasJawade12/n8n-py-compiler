# n8n2py: complete project documentation

**What this is:** a compiler that turns an exported n8n workflow (JSON) into a Python project
you can run and test, and that behaves like the original.
**Status:** Phases 1–5 of 10 are done (as of 2026-12-14).
**Location:** `Documents/Architecter/n8n-py-compiler/`. This is its own git repository; nothing is committed yet.

This document records **what was built, how it works, and why each decision was made**. The
shorter documents it draws on are listed in [section 17](#17-document-map).

---

## Contents
1. [Goal and ground rules](#1-goal-and-ground-rules)
2. [Decisions made with the user, and why](#2-decisions-made-with-the-user-and-why)
3. [Timeline of the work](#3-timeline-of-the-work)
4. [Architecture](#4-architecture)
5. [Phase 1: scaffold and design](#5-phase-1-scaffold-and-design)
6. [Phase 2: frontend (parsing and checking)](#6-phase-2-frontend-parsing-and-checking)
7. [Phase 3: intermediate representation (IR)](#7-phase-3-intermediate-representation-ir)
8. [Phase 4: analysis and optimization](#8-phase-4-analysis-and-optimization)
9. [Phase 5: Python backend, runtime, validation](#9-phase-5-python-backend-runtime-validation)
10. [The generated Python project](#10-the-generated-python-project)
11. [Migration report and statuses](#11-migration-report-and-statuses)
12. [Diagnostic code catalogue](#12-diagnostic-code-catalogue)
13. [Quality reviews and what they fixed](#13-quality-reviews-and-what-they-fixed)
14. [Testing](#14-testing)
15. [Known limitations](#15-known-limitations)
16. [Roadmap (Phases 6–10)](#16-roadmap-phases-610)
17. [Document map](#17-document-map)
18. [How to …](#18-how-to-)

---

## 1. Goal and ground rules

The brief (from a ChatGPT conversation the user pasted) asked for a **real compiler**: not a
JSON-to-Python template and not one big AI prompt. Its pipeline is:

> parse → analyse → intermediate representation → optimize → generate Python → test → repair → report

The engineering rules from the brief that shape everything below:

| Rule | How it is applied |
|---|---|
| Never generate Python directly from raw JSON | Code generation reads only the IR (ADR-002) |
| IR independent of Python | IR uses neutral operation names (`flow.if`, `http.request`); there are no Python types in it |
| Preserve n8n execution semantics | The runtime reproduces item lists, paired items, v1 order, retries and error outputs (section 9.3) |
| Handle unsupported nodes explicitly | They block generation, or become stubs that raise an error; they are never "converted" silently |
| Never expose credentials | Secrets become environment-variable references and are redacted from notes and sample data |
| Never claim success without validation | Report statuses `unverified` and `partial`, plus a `not_verified` list in every report |
| Keep compiler passes testable | Each pass is a pure function on the IR, with unit tests |
| Do not mix with other projects | `project-architect/` (an unrelated SDLC tool) was inspected but not touched or reused |

---

## 2. Decisions made with the user, and why

| # | Decision | Source | Why |
|---|---|---|---|
| 1 | **No AI at all.** The brief's "agents" (LangGraph and others) were removed. | User: "no ai … it is complete automation" | Output must be repeatable and auditable: the same input always gives byte-identical output. Each agent role was replaced by a deterministic component (ADR-001): expression conversion uses the parser and translator; node mapping uses the converter registry; repair uses a rule catalogue (Phase 7); review uses ruff, clippy and tests. |
| 2 | **Deliverable is a single executable** (`n8n2py.exe`) | User: "complete exe file which migrate the node to codebase" | Users install nothing. The Python runtime and templates are compiled into the binary (`include_str!`). |
| 3 | **The compiler is written in Rust**; the output is still Python | User chose "Compiler written in Rust" | One small native exe (2.5 MB), fast, and memory-safe, which matters because it parses untrusted input. The early Python scaffold from Phase 1 was deleted. |
| 4 | Generated code = **thin per-node modules plus a shared runtime** | My design (ADR-003, ADR-009) | n8n behaviour is implemented and tested once; generated code stays short and readable; a runtime fix applies to every recompiled project. |
| 5 | **Strict by default** (unsupported → blocked) with an `--allow-stubs` opt-in | Adopted from the prior-art review (section 13.2) | A blocked migration is honest. A stub that "looks converted" is not. |
| 6 | No reuse of n8n's own node packages | Prior-art review | They are GPL-licensed and need Node.js, which conflicts with a self-contained exe. |

---

## 3. Timeline of the work

| Step | User request | Result |
|---|---|---|
| Plan | Pasted spec | Architecture plan; revised for "no AI" and "single exe" |
| Phase 1 | (approved plan) | Repository scaffold, 3 design docs, ADRs, 5 sample workflows |
| Switch | "RUST SHOULD BE IN THIS" | Rebuilt the scaffold as a Rust crate; Python scaffold removed |
| Phase 2 | "Start Phase 2" | Frontend: parser, expression lexer/parser, symbol table, semantic checks (20 tests) |
| Phase 3 | "Start Phase 3" | IR schema, builder, validator, versioning, save/load (28 tests) |
| Review 1 | "check the quality … then Phase 4" | 8 defects fixed, including a crash |
| Phase 4 | (same request) | Control-flow graph, data flow, types, dependencies, 7 optimization passes (46 tests) |
| Phase 4 completion | "Phase 4 was not complete" | Audit against the spec; added branch, merge and loop analysis, the item model, schema propagation and 2 more passes (52 tests) |
| Prior art | ChatGPT link + "review … git repo" | Spec compared with 4 existing GitHub projects; ideas adopted |
| Review 2 | "check the quality of it" | Independent review plus a 50,000-case stress test; 13 defects fixed (62 tests) |
| Phase 5 | "start with next phase" | Python backend, runtime, validation, `compile` command (78 Rust + 22 Python tests) |

---

## 4. Architecture

### 4.1 Pipeline

```
workflow.json
   │  Frontend (src/frontend)
   │    raw.rs        tolerant reader of n8n's JSON export
   │    parser.rs     → typed AST (nodes, connections, settings, triggers)
   │    expr_lexer/expr_parser.rs   {{ … }} → expression AST
   │    symbols.rs, semantic.rs     symbol table + diagnostics
   ▼
 AST ──► IR builder (src/ir)  → IR v1.2.0  (validated, versioned, JSON-serialisable)
   │
   │  Analysis (src/analysis): control-flow graph · branches · merges · loops · data flow ·
   │                           item model · types/schemas · dependencies
   │  Optimization (src/optimize): 9 behaviour-preserving passes, --no-opt / --skip-pass
   ▼
 Optimized IR ──► Backend (src/backend)
   │    converter registry → Python syntax tree (py.rs) → source text
   │    expression translator (pyexpr.rs) · value lowering (values.rs)
   │    project generator + embedded runtime (runtime_files.rs)
   ▼
 Python project ──► Validation (src/validate): syntax · lint · imports · generated tests
   ▼
 migration_report.json   (src/pipeline.rs)
```

### 4.2 Why a compiler pipeline and not a direct converter
- **Separation of concerns.** Parsing quirks of n8n's export format stay in the frontend.
  Python details stay in the backend. Each can change without touching the other.
- **One place to analyse.** Reachability, loops, types and secret handling are computed once
  on the IR, and every later stage benefits.
- **Testability.** Each stage has a well-defined input and output, so each has its own tests.
- **Future targets.** Because the IR has no Python in it, another backend could be added later.

### 4.3 Source layout

```
n8n-py-compiler/
  Cargo.toml  rustfmt.toml  README.md  .gitignore
  src/
    main.rs            CLI: compile | analyze | ir | ui (ui = Phase 8)
    lib.rs             module list, VERSION, IR_VERSION ("1.2.0")
    diagnostics.rs     Severity + Diagnostic (code, message, node, param)
    pipeline.rs        end-to-end compile + migration report
    frontend/          raw, ast, parser, expr_lexer, expr_parser, catalog, symbols, semantic
    ir/                schema, builder, validator, migrations, serialize
    analysis/          cfg, conditions, flow, items, dataflow, types, deps
    optimize/          consteval, util, passes, pass manager (mod.rs)
    backend/           py, pyexpr, values, converters, runtime_files, mod (generator)
    jsxlate/           Code-node JavaScript (Phase 5: `return <expr>;` only)
    validate/          runs checks on generated projects
    repair/ server/    empty placeholders (Phases 7 and 8)
  runtime_py/
    runtime/           Python runtime copied into generated projects
    templates/         main.py, conftest.py, test_workflow.py
    tests/             runtime unit tests (pytest)
  tests/               Rust integration tests + fixtures/workflows/*.json
  examples/stress.rs   mutation stress test
  docs/                this file, design docs, ADRs, reviews
```

---

## 5. Phase 1: scaffold and design

**What:**
- The crate scaffold and CLI skeleton.
- `docs/architecture.md`, `docs/compiler_design.md` and `docs/implementation_plan.md`.
- ADRs 001–005.
- Five sample workflows, generated by `tests/fixtures/make_fixtures.py`:

| Fixture | Exercises |
|---|---|
| `01_manual_set` | Manual trigger, Edit Fields with `{{ $json.name ?? 'world' }}` |
| `02_webhook_if` | Webhook (responds with last node), IF v2 strict number comparison, pinned input |
| `03_schedule_http_switch` | Schedule trigger, HTTP Request with a header credential, Split Out, Switch with fallback, pinned HTTP response |
| `04_loop_code_merge` | Code node, Loop Over Items, Filter, Wait, Edit Fields with `$('Make Items')`, Merge |
| `05_unsupported_node` | An unknown node type (must be reported, never "converted") |

**Why:** the brief asked for the architecture before any code. The fixtures give every later
phase the same inputs to test against.

---

## 6. Phase 2: frontend (parsing and checking)

### 6.1 Raw reader: `frontend/raw.rs`
- Uses serde with every field optional and defaulted. **Why:** real exports vary by n8n
  version (missing `id`, missing `typeVersion`, `null` outputs in `connections`).
- Accepts a one-element array and a `{ "data": … }` wrapper. **Why:** these are both common
  shapes when exporting or copy-pasting from n8n.

### 6.2 Parser: `frontend/parser.rs` → AST (`frontend/ast.rs`)
Produces typed nodes:
- `WorkflowNode`: name, id, type, version, position, parameters, flags, retry, error policy, credentials, notes.
- `WorkflowConnection`: source, output index, target, input index, kind.
- `WorkflowSettings`, triggers, and parameters as `ParamValue` (Null / Bool / Num / Str / Expr / List / Map).

Details that are deliberate:
- **`onError` mapping.** The legacy `continueOnFail: true` means "continue with regular
  output". The newer `onError` values are mapped one-to-one.
- **Retry defaults** match n8n: `maxTries` 3 and `waitBetweenTries` 1000 ms.
- **Execution order:** `settings.executionOrder: "v1"` gives v1; anything else gives legacy.
- **Connection kind:** the outer key in `connections` (`main`, `ai_tool`, …) decides the
  kind, not the `type` field on the target. This was fixed in review 2.
- **Strings starting with `=`** are expressions; anything else is a literal. This is n8n's rule.

### 6.3 Expression lexer and parser: `expr_lexer.rs`, `expr_parser.rs`
- **Template splitting** (`split_template`) finds `{{ … }}` while understanding strings and
  nested braces, so `{{ "}}" }}` works.
- **Tokenizer** covers:
  - numbers: decimal, exponent, hex; only finite values are accepted;
  - strings with full escapes: `\n`, `\xHH`, `\uHHHH`, `\u{…}`, surrogate pairs, line continuations;
  - template literals;
  - `//` and `/* */` comments;
  - punctuation, including `?.` (told apart from `? .5`).
- **Pratt parser** for the JavaScript expression subset: literals, arrays, objects with
  spread, member access, index, optional chaining, calls, `new`, unary operators
  (`! - + typeof void`), binary operators with correct precedence, `**` (right-associative),
  ternary, arrow functions and template literals.
- **JavaScript syntax rules are enforced:** `-2 ** 2` and `a || b ?? c` are syntax errors in
  JavaScript, so they are rejected here too.
- **Depth limit (128).** **Why:** hostile input must never crash the compiler. Deep nesting
  is reported as an error instead of overflowing the stack.
- Anything unsupported becomes `Expr::Opaque` plus warning W030. **Why:** the compiler must
  never guess at meaning.
- **`analyze()`** records, for each expression:
  - referenced nodes, `$json` paths and env vars;
  - whether it reads the current item;
  - whether it is *impure* (`$now`, `Math.random`, `$env`, …). Impure expressions are never
    constant-folded.

### 6.4 Symbol table and semantic checks: `symbols.rs`, `semantic.rs`, `catalog.rs`
- The symbol table holds node names and ids, used input/output ports, each node's
  expressions, and credential types.
- The semantic checks emit the codes in [section 12](#12-diagnostic-code-catalogue).
- **Loops are not rejected.** A cycle through Loop Over Items is information only (I040);
  any other cycle is a warning (W041). **Why:** the brief says legitimate n8n loops must not
  be refused.
- `catalog.rs` lists the node types and version ranges the compiler knows about.

---

## 7. Phase 3: intermediate representation (IR)

### 7.1 Schema (`ir/schema.rs`, version **1.2.0**)

```
IrWorkflow {
  ir_version, meta{name, n8n_id, source_hash (FNV-1a), compiler_version, active},
  settings{execution_order, timezone, error_workflow, execution_timeout_s},
  nodes[IrNode], edges[IrEdge{src, src_output, dst, dst_input}],
  triggers[{node, kind}], credentials[{key, cred_type, name, used_by}],
  secrets[{key, node, param}], pin_data{node_id → items},
  diagnostics[], shared_exprs[], optimizations[], requirements[]
}
IrNode {
  id ([a-z0-9_], unique), name (original), kind, op ("flow.if"…),
  source{n8n_type, type_version, n8n_id, position},
  params[{name, value: IrValue}], inputs (count), outputs (labels),
  error_policy, retry{enabled, max_tries, wait_ms},
  flags{disabled, always_output_data, execute_once}, credentials[], notes
}
IrValue = Const | Expr{src, ast, info} | Template{src, parts, info}
        | Secret{key} | Opaque{src, reason} | List | Map
```

**Why these choices:**
- **Ids are safe identifiers.** Any target language can use them as names. The original
  name is kept, because expressions refer to nodes by name.
- **Port labels are explicit.** IF → `true,false`. Switch → one per rule, plus `fallback`
  when enabled. Loop → `done,loop`. Filter → `kept` (+`discarded`). Merge → `numberInputs`.
  An `error` port is added when `onError = continueErrorOutput`. Ports are capped at 64
  (IR104) against hostile values.
- **`source_hash`** ties generated output to the exact input file.
- **`pin_data`** keeps n8n's recorded sample data. It is used as test input, with secrets
  redacted.

### 7.2 Builder (`ir/builder.rs`)
- Maps each n8n type to an op with `op_for()`. Unknown types get `kind = unsupported`,
  shown explicitly.
- Turns names into ids (`By Status` → `by_status`); collisions get suffixes, and ids that
  start with a digit get an `n_` prefix.
- **Secrets** are lifted out in three ways:
  - **Credentials:** become `CRED_<TYPE>_<NAME>` references; the values are never read.
  - **Literal secrets in parameters:** become `SECRET_<NODE>_<PATH>` environment-variable
    references. Detection is by key name (`password`, `apiKey`, `token`, …), by value pattern
    (`Bearer …`, `sk-…`, `ghp_…`, `AKIA…`, …), by header pairs (`{name: "X-API-Key", value}`),
    by constant expressions in secret slots, and by numeric passwords. Keys are made unique.
  - **Notes and pinned data:** credential-like text is redacted (IR111).
- **Why:** generated code must never contain a credential, and the IR itself is a saved
  artifact that must be safe to share.

### 7.3 Validator, versioning, saving and loading
- **`validator.rs`** (V001–V040) checks ids, ops, kind/op agreement, ports, edges, triggers,
  credential and secret references, leftover literal secrets, and pin data.
  **Why:** every optimization pass is re-validated, and broken output is rolled back.
- **`migrations.rs`** upgrades older IR documents step by step and rejects newer major
  versions. **`serialize.rs`** loads in this order: migrate, then deserialize, then validate.
  **Why:** saved IR files must stay loadable as the schema evolves.
- **Determinism:** the same input gives the same IR, byte for byte (tested).

---

## 8. Phase 4: analysis and optimization

### 8.1 Analyses (`src/analysis/`)

| Module | Computes | Why |
|---|---|---|
| `cfg.rs` | Graph (petgraph), nodes reachable from triggers, loops (strongly connected components) and their headers, branch and merge points, a static schedule, paths (capped at 256) | Basis for dead-node removal, reports and ordering |
| `conditions.rs` | Constant evaluation of IF/Filter conditions, **only when every option is a literal** | Safe constant-branch folding (see the bug fixed in review 2) |
| `flow.rs` | Per-output status (always / never / dynamic), statically unreachable nodes, merge inputs, loop structure (batch size, return edges, `done` wired?) | Finds dead branches; F001/F002, M001, L001/L002 |
| `items.rs` | Item mode per node (per-item, once, aggregate); paired-item lineage for `$('X').item` | n8n resolves `.item` through lineage; D001 warns when lineage is broken |
| `dataflow.rs` | Which nodes are referenced by expressions or Code text; fields written by Set | Never delete or rewire a node another node reads |
| `types.rs` | Type lattice and schema propagation | T001 (wrong type in a strict condition), T002/T003 (missing or wrong-type fields) |
| `deps.rs` | Capabilities needed (HTTP, webhook, scheduler, database), external hosts, credentials, implicit dependencies | Drives `requirements` and the report |

### 8.2 Optimization passes (`src/optimize/`)

| Pass | Effect | Safety rule |
|---|---|---|
| `expr_simplify` | Simplifies expression ASTs (e.g. `!!x` in a boolean context, `(x)`) | Pure rewrites only |
| `const_fold` | Folds pure constant expressions, using a JavaScript-faithful evaluator (`consteval.rs`); merges literal template parts | Never folds impure expressions (`$now`, `$env`, random) |
| `const_branch` | Removes IF/Filter branches that can never fire | Only with literal options, and only when the condition is fully constant |
| `disabled_elision` | Bypasses disabled nodes (n8n passes input to output 0) | The rewiring rules below |
| `noop_elision` | Removes No-Op nodes | The rewiring rules below |
| `dead_nodes` | Removes nodes no trigger can reach that nothing references | Never removes referenced or pinned nodes |
| `redundant_ops` | Removes a Filter that repeats an identical, pure Filter | (Removing "empty" Edit Fields was **dropped**: it can strip binary data) |
| `extract_helpers` | Marks expressions used in several places; the backend emits them once in `workflow/helpers.py` | Marking only |
| `prune_dependencies` | Computes `requirements` (runs even with `--no-opt`) | Read-only |

**Rewiring rules** (`optimize/util.rs`): a node is bypassed only when *all* of these hold:
- it is not a trigger, and not referenced or pinned;
- it has no special flags (retry, error policy, executeOnce, alwaysOutputData);
- it has exactly one input;
- its predecessor's output does not fan out (fan-out would change sibling order);
- its chosen output is connected;
- the rewiring creates no duplicate edges.

**Why:** each rule closes a way in which removing a node would change what n8n executes or returns.

**The pass manager** runs passes to a fixpoint (at most 4 rounds). It validates after each
pass, rolls back passes that produce invalid IR, and records every change. `--no-opt`
disables all passes; `--skip-pass NAME` disables one. **Why:** the brief asks for a
debugging switch.

---

## 9. Phase 5: Python backend, runtime, validation

### 9.1 Python syntax tree (`backend/py.rs`)
- `Py` nodes (Name, Str, Int, Float, Attr, Call, Lambda, IfExp, Walrus, Dict, …) plus a
  printer. Compound expressions are always parenthesised; string literals and docstrings are
  escaped.
- **Why:** the brief says not to rely on string concatenation. Building a tree makes every
  emitted construct well-formed by design, and makes injection through node names or
  parameter text impossible (tested: `"""` in a node name can't break out of a docstring).

### 9.2 Expression translator (`backend/pyexpr.rs`)
Each `{{ }}` becomes a Python lambda that calls JavaScript-semantics helpers:

| JavaScript | Python emitted |
|---|---|
| `$json.a + 1` | `J.add(O.get(c.json, "a"), 1)` |
| `$('Make Items').all().length` | `O.get(O.call(c.dollar("Make Items"), "all", []), "length")` |
| `x ? 1 : 2` | `(1 if J.truthy(x) else 2)` |
| `a && b` | `J.and_(a, (lambda: b))` (short-circuit kept) |
| `arr.map(n => n * 2)` | `O.call(arr, "map", [(lambda v_n=J.U, *_: J.mul(v_n, 2))])` |
| `$json.a?.b.c` | `(J.U if J.nullish_p((_t1 := O.get(c.json, "a"))) else O.get(O.get(_t1, "b"), "c"))` |
| `typeof undeclared` | `"undefined"` (no ReferenceError, as in JavaScript) |

**Why helpers instead of native Python operators:** JavaScript differs from Python in many
places, and n8n users rely on JavaScript behaviour. Examples: `"1" + 2 = "12"`; `[] + {}`;
`null == undefined`; `"10" < "9"`; truthiness of `""` and `0`; `0.1 + 0.2`; number
formatting (`1e21`, `1e-7`). `J.*` reproduces those rules.

**What is rejected** at compile time: `in`, `instanceof`, bitwise operators, `this`,
unsupported `$` variables (e.g. `$fromAI`), and `new` for anything except `Date`. Each
rejection names the construct.

### 9.3 Runtime (`runtime_py/runtime/`, copied into each project)

| File | Responsibility |
|---|---|
| `jsvalues.py` | `undefined`, truthiness, `ToString`/`ToNumber`, `+ - * / % **`, `==`/`===`, comparisons, `&& \|\| ??`, array and object literals with spread, templates, `JSON.stringify` |
| `jsobjects.py` | Property access, String/Array/Number methods, `Math`, `JSON`, `Object`, `parseInt`, a Luxon-style `DateTime` (`$now.minus({hours:1}).toISO()`); unknown methods raise `Unsupported` (never ignored) |
| `items.py` | `Item{json, binary, node, parent}`; the parent link is the paired-item lineage |
| `context.py` | What `$json`, `$input`, `$('X')`, `$node["X"]`, `$items()`, `$now`, `$env`, `$execution`, `$workflow`… resolve to |
| `params.py` | `E` (expression), `T` (text template), `Secret` (reads env at runtime), `Opaque` |
| `engine.py` | The n8n execution engine (below) |
| `credentials.py` | Credential lookup: env vars `CRED_X_<FIELD>`, then a git-ignored `credentials.json` |
| `config.py` | Minimal `.env` loader (no dependency) |
| `scheduler.py` | Interval and 5/6-field cron scheduling without dependencies |
| `webhook_server.py` | FastAPI app: one route per Webhook trigger; `onReceived` or `lastNode` responses |
| `nodes/*.py` | Node implementations: `triggers`, `flow` (IF, Switch, Filter, Merge, Loop, Wait, NoOp), `conditions`, `data` (Set, Split Out, Code), `http` |

**Engine semantics, and why each matters:**
- **v1 order:** depth-first; output 0 first; children ordered by canvas position. Legacy order
  is breadth-first. In n8n the order changes the results whenever nodes read each other's
  outputs.
- **Multi-input nodes** (Merge) wait until every connected input has data. If nothing else
  can run, they run with partial data, as n8n does.
- **Per node:**
  - disabled nodes pass input through;
  - `executeOnce` uses the first item only;
  - retries are capped at 5 tries, with waits capped at 5 s (n8n's limits);
  - `onError`: stop, continue with regular output, or continue with an error output;
  - `alwaysOutputData` emits one empty item.
- **Paired items:** every output item points to its input item, so `$('X').item` finds the
  matching ancestor.
- **Injectable `now`, `sleep` and `http`:** tests run with a fixed clock, instant waits and
  mocked HTTP.

**Node behaviours implemented** (with n8n's version differences):
- **IF:** v2 filter conditions, plus v1 legacy conditions.
- **Condition evaluation:** n8n's strict and loose type validation (strict gives n8n's
  "Wrong type" error); case sensitivity and `ignoreCase`; string, number, date, boolean and
  array operators.
- **Switch v3:** rules, all-matching outputs, fallback (`extra` or an index); expression mode.
- **Edit Fields:**
  - v1/v2 `values`;
  - v3.0–3.2 `fields`;
  - v3.3+ `assignments` with `includeOtherFields`;
  - raw JSON mode, dot notation, type conversion, and binary stripping (3.4+).
- **Merge:** append, combine by position/fields/all, choose branch; v2 append and pass-through.
- **Loop Over Items:** batches, a `done` output with every processed item, and the reset option.
- **HTTP Request v3–4.2:** query, headers, JSON / form / raw bodies; generic header, basic,
  query and bearer auth; timeout; never-error; full response; response format.
- **Others:** Split Out (include modes, destination field) and Wait (time interval or
  specific time).

### 9.4 Converter registry (`backend/converters.rs`)
Each converter declares:
- the IR op;
- the supported **version range**;
- the runtime module and function;
- the pip packages it needs;
- **compile-time checks** on constant parameters (e.g. Merge `joinMode` other than
  `keepMatches` is refused with a reason).

A test makes sure version ranges never overlap and every priority op is covered.
**Why:** the brief asks for plugin-style converters with explicit version support. A
node is "converted" only when a converter accepts its version *and* its modes.

| Op | n8n versions | Notes |
|---|---|---|
| trigger.manual | 1 | |
| trigger.webhook | 1–2.1 | path must be constant; `onReceived`/`lastNode` responses |
| trigger.schedule | 1–1.2 | constant rule |
| http.request | 3–4.2 | generic auth types, and predefined `httpHeaderAuth` / `httpBasicAuth` / `httpQueryAuth` / `httpBearerAuth` |
| flow.if | 1–2.2 | |
| flow.switch | 1 | v1: one value against rules, first match wins, fallback output |
| flow.switch | 3–3.2 | rules / expression |
| data.set | 1–3.4 | manual / raw |
| data.code | 1–2 | JavaScript `return <expr>;` (Phase 5 subset) |
| flow.merge | 1 | v1 modes: append, passThrough, wait, multiplex, mergeByIndex, mergeByKey, keep/removeKeyMatches |
| flow.merge | 2–3.1 | see modes above (v2 `combine` maps onto the v3 combine modes) |
| flow.loop | 3 | |
| data.split_out | 1 | |
| flow.filter | 2–2.2 | |
| flow.wait | 1–1.1 | time-based only |
| flow.noop | 1 | |
| flow.stop_and_error | 1 | message or error object; generated tests treat it as the workflow's designed outcome |

### 9.5 Generator (`backend/mod.rs`, `values.rs`, `runtime_files.rs`)
- **Value lowering:** constants become Python literals; expressions become
  `E(lambda c: …, "<original source>")`; text with `{{ }}` becomes `T(…)`; secrets become
  `Secret("ENV_KEY")`. **Why keep the original source:** error messages and reviewers can see
  what the n8n expression was.
- **Only the needed runtime modules and packages are emitted.** Example: a Manual + Set
  workflow gets no HTTP, Flow, webhook or scheduler code, and no third-party packages.
- **Deterministic:** the same IR gives identical files (tested).

### 9.6 Validation (`src/validate/`)
Checks run in order:
1. **python_syntax:** every `.py` file is parsed with `ast.parse`. Nothing is executed.
2. **packages:** each required package is checked as importable.
3. **lint:** `ruff check` for undefined names and invalid code (if ruff exists).
4. **imports:** `import main, workflow.graph` (loads every node module).
5. **tests:** `python -m pytest` on the generated tests.

**Isolation (Phase 5 level):**
- Child processes only.
- The **environment is cleared**: no secrets and no `PYTHON*` variables are inherited.
- A 300-second limit; the process is killed when it expires.
- Generated tests block non-loopback network access.
- **Why:** generated code is never executed inside the compiler process, and a run can't
  leak the user's secrets.
- OS-level sandboxing with resource limits is Phase 7.

**Honest outcomes:**
- A missing tool or package makes the check `unverified`, never `passed`.
- Skipped tests (see section 10.2) make the result `unverified`.

### 9.7 Pipeline and CLI (`src/pipeline.rs`, `src/main.rs`)

```
n8n2py compile <workflow.json> -o <dir> [--no-opt] [--skip-pass NAME] [--allow-stubs] [--no-validate]
n8n2py analyze <workflow.json> [--json]
n8n2py ir <workflow.json> [-o ir.json] [--no-opt] [--skip-pass NAME]
```
- **Output-folder safety:** `compile` refuses a non-empty output folder unless it is a
  previous n8n2py output. **Why:** it must never delete a user's unrelated files (tested).
- **Exit codes:** 0 = success / partial / unverified; 1 = failed or error; 3 = blocked.

---

## 10. The generated Python project

### 10.1 Layout
```
main.py                       run once / serve (webhooks + schedules)
workflow/graph.py             NODES (NodeSpec per node), EDGES, TRIGGERS, STUBS, WORKFLOW
workflow/nodes/node_<id>.py   PARAMS + async run(ctx, inputs)
workflow/helpers.py           shared expressions (only if any)
runtime/                      only the modules this workflow needs
tests/test_workflow.py        generated tests;  tests/fixtures.json;  tests/conftest.py (network block)
requirements.txt  requirements-dev.txt  .env.example  credentials.example.json  .gitignore
pytest.ini  migration_report.json
```

Example node module (generated from fixture 03):
```python
"""Node 'Get Orders' — n8n-nodes-base.httpRequest v4.2 → http.request. ..."""
from runtime import jsobjects as O, jsvalues as J
from runtime.params import T
from runtime.nodes import http

PARAMS = {
    "authentication": "genericCredentialType",
    "genericAuthType": "httpHeaderAuth",
    "method": "GET",
    "url": T(lambda c: J.n8n_template(["https://api.example.com/orders?since=",
             O.call(O.call(c.now, "minus", [J.obj([("hours", 1)])]), "toISO", [])]),
             "=https://api.example.com/orders?since={{ $now.minus({hours: 1}).toISO() }}"),
}

async def run(ctx, inputs):
    return await http.request(ctx, inputs, PARAMS, 4.2)
```

### 10.2 Generated tests: what they prove and what they don't
- **`test_graph_is_consistent`:** every edge points at an existing node and port.
- **`test_trigger_runs_end_to_end` (one per trigger):**
  - **Inputs:** the trigger's pinned data, or a default input.
  - **Mocked I/O:** HTTP is mocked; a node's pinned output becomes its mock response.
    Waits are instant, the clock is fixed, and credentials are fake.
  - **Pass condition:** the workflow must finish with no error.
  - **Stub hit:** reaching a stub gives **xfail**, never pass.
  - **No recorded HTTP response:** a failure after such a node gives **skip**, which makes
    the result unverified. The test can't know the real response shape.
- **They don't prove** equivalence with real n8n. That is Phase 7, and every report says so.

---

## 11. Migration report and statuses

`migration_report.json` contains:
- the compiler and IR versions;
- the workflow name, id and source hash;
- the **status**;
- a summary of node counts;
- **per-node results** (status, module, problems);
- the optimization log;
- all diagnostics;
- the required environment variables and packages;
- validation checks with details;
- a **`not_verified`** list.

| Status | Meaning |
|---|---|
| `success` | Every node converted and every check passed |
| `partial` | Generated, but some nodes are stubs or have untranslatable values (`--allow-stubs`) |
| `unverified` | Generated, but some checks could not run (missing Python/package, skipped tests, `--no-validate`) |
| `failed` | A check failed |
| `blocked` | Unsupported nodes and stubs not allowed: only the report is written |

---

## 12. Diagnostic code catalogue

| Code | Stage | Meaning |
|---|---|---|
| E001 / E002 | frontend | Duplicate node name / id |
| E003 / E004 | frontend | Connection from / to an unknown node |
| E012 | frontend | Expression references an unknown node |
| W010 | frontend | Workflow has no trigger |
| W011 | frontend | Node not reachable from any trigger |
| W013 | frontend | Expression references a node that is not upstream and may not have run |
| W020 / W021 | frontend | Unsupported node type / version |
| W030 | frontend | Expression outside the supported subset |
| W041 / I040 | frontend | Cycle without / through a loop-capable node |
| I018 | frontend | Node disabled (data passes through) |
| I022 | frontend | Integration recognised, but no converter yet |
| IR100 | IR | Node has no IR operation (explicit unsupported) |
| IR101 / IR102 | IR | A connection uses an output / input the node does not declare |
| IR103 | IR | Non-main (AI) connections dropped |
| IR104 | IR | Port count out of range, capped at 64 |
| IR110 | IR | Literal secret moved to an environment variable |
| IR111 | IR | Credential-like text redacted from notes / pinned data |
| V001–V040 | validator | IR integrity (version, ids, ops, ports, edges, triggers, credentials, secrets, pin data) |
| F001 / F002 | analysis | Branch output can never receive items (constant condition) / node only reachable through such outputs |
| M001 | analysis | Merge input not connected (node may wait or emit only the other input) |
| L001 / L002 | analysis | Loop structure issue / batch size < 1 |
| D001 | analysis | Paired-item lineage broken for `.item` |
| T001 | analysis | Wrong type in a strict condition |
| T002 / T003 | analysis | Field missing or wrong type for the consuming node |

---

## 13. Quality reviews and what they fixed

### 13.1 Review 1 (after Phase 3): 8 defects
- Exponent numbers (`1e-5`).
- Non-finite numbers breaking the IR round trip.
- Comments inside expressions.
- Duplicated `$json` path prefixes.
- **A stack-overflow crash** on deeply nested expressions (now a depth-limit error).
- Missed secrets in `{name, value}` header pairs and in Basic/Token auth.
- A mismatch between the validator's and the builder's secret rules.
- Wrong Switch output count in expression mode.
- (Plus a number-lexer underflow panic and a clippy warning.)

### 13.2 Prior-art comparison (ChatGPT link review)
Four existing projects were compared:
- [nCode](https://github.com/opsingh861/nCode)
- [c4snipes/n8n-transpiler](https://github.com/c4snipes/n8n-transpiler)
- [TheDistanceHQ/n8n-to-code](https://github.com/TheDistanceHQ/n8n-to-code) (GPL)
- [francofuji/n8n-to-python-transpiler](https://github.com/francofuji/n8n-to-python-transpiler) (GPL)

None of them documents paired items, v1 order, error outputs or retries, and none tests its
output against n8n.

**Adopted:**
- strict-by-default plus `--allow-stubs`;
- a webhook app vs plain script depending on the trigger;
- credentials from env vars then a file, plus `credentials.example.json`;
- ruff formatting and checking of the output;
- a corpus of real exports (Phase 10).

**Rejected:** shims that run n8n's own node code (GPL licence, and they need Node.js).

### 13.3 Review 2 (after Phase 4): 13 defects
- **Method:** an independent reviewer that was not shown my conclusions; a 50,000-case
  mutation stress test (0 crashes, 0 round-trip failures); clippy pedantic; rustfmt.
- **Fixes:**
  - three crash vectors (`typeof`/`new`/template nesting);
  - **wrong branch deletion**, because real IF exports store `caseSensitive` as an expression;
  - secret leaks via expressions, numbers, notes and pinned data;
  - JavaScript syntax rules (`-2**2`, `|| ??`);
  - string escape decoding, and `}` inside `${}`;
  - a port-count denial-of-service;
  - identity-Set removal dropping binary data;
  - secret key collisions;
  - AI connections treated as data edges;
  - unsupported triggers that could be bypassed.
- Full table: `docs/reviews/2026-12-14-code-quality.md`.

### 13.4 Found during Phase 5
- **Webhook server bug:** FastAPI treated the handler's default argument as a request-body
  field. Fixed with a closure, and covered by an end-to-end test.
- **Test-design flaw:** HTTP mocks without recorded data could fail later nodes. Such
  results are now classed as unverified instead of failed or passed.

---

## 14. Testing

| Suite | Count | What |
|---|---|---|
| Unit tests in `src/` | 25 | Lexer, parser, Python printer, translator, converter registry, jsxlate |
| `tests/frontend.rs` | 8 | Parsing and semantic checks on fixtures and edge cases |
| `tests/ir.rs` | 10 | Builder, validator, secrets, determinism, versioning |
| `tests/analysis_opt.rs` | 16 | Analyses and each optimization pass |
| `tests/review_regressions.rs` | 8 | One per review-2 defect |
| `tests/backend_e2e.rs` | 9 | Compiles samples, runs the generated tests, runs the workflows and checks n8n behaviour (strict types, branches, Switch routing, loop stop, webhook HTTP response), stubs, output-folder safety |
| `tests/phase1_scaffold.rs` | 2 | Fixture consistency |
| `runtime_py/tests` (pytest) | 22 | JavaScript semantics and engine semantics (order, retries, error output, disabled, loop, paired items) |
| `examples/stress.rs` | 50,000 cases | Mutated workflows and expressions through every stage, including code generation |

Commands:
```powershell
cargo test
```
```powershell
cargo clippy --all-targets
```
```powershell
cargo fmt --check
```
```powershell
python -m pytest runtime_py/tests
```
```powershell
cargo run --release --example stress
```

The Python-executing tests skip with a printed message when no Python 3.10+ is present.
They are never counted as passed in that case.

---

## 15. Known limitations

- **Code node:** only `return <expression>;`. Statements are Phase 6. Python-language Code
  nodes are not supported.
- **Integrations not converted yet:** Postgres, MySQL, Slack, Email, Google Sheets, Respond
  to Webhook.
- **HTTP Request:** no predefined-credential auth, multipart bodies, pagination, batching,
  or query/headers given as JSON.
- **Other node gaps:**
  - Wait: only time-based (no webhook or form resume);
  - Switch: v1/v2 not supported;
  - Filter: v1 not supported;
  - HTTP Request: v1/v2 not supported.
- **Schedule:** the "every N days" rule uses a day-of-month cron step. This can differ from
  n8n around month ends.
- **Equivalence:** generated tests are smoke tests. There is **no comparison against a real
  n8n run yet** (Phase 7).
- **Isolation:** validation isolation is a child process with a cleared environment, a time
  limit and a network block in the tests. OS-level sandboxing is Phase 7.
- **Not built yet:** `--zip`, the UI and the repair loop (Phases 7–8).
- **Expression gaps:** regex literals, assignment and `function` bodies inside `{{ }}` are
  unsupported. `$fromAI` and other AI-specific variables are unsupported.

---

## 16. Roadmap (Phases 6–10)

| Phase | Content |
|---|---|
| 6 | JavaScript-subset translator for Code nodes: `const/let/var`, if/else, for/for-of, while, return, functions, and common methods → Python syntax tree; differential tests |
| 7 | Equivalence testing (pinned data, optional live n8n via its API), test generation for branch coverage, OS sandbox, rule-based repair loop with correction history, security scan |
| 8 | Local UI: Rust HTTP server + React (upload, graph preview, compatibility report, live stage progress, code viewer, test results, downloads incl. zip) |
| 9 | Packaging: release exe with embedded UI, smoke test on a clean machine |
| 10 | End-to-end on real exported workflows of increasing complexity; fix gaps; integration converters |

---

## 17. Document map

| Document | Content |
|---|---|
| `README.md` | Quick start and supported nodes |
| `docs/architecture.md` | Phase diagram, module layout, data flow |
| `docs/compiler_design.md` | Detailed design of each pass |
| `docs/implementation_plan.md` | Phases, exit criteria, status log |
| `docs/decisions/ADR-001…009` | One file per architectural decision |
| `docs/reviews/2026-12-14-spec-and-prior-art.md` | Spec audit and comparison with existing projects |
| `docs/reviews/2026-12-14-code-quality.md` | Review-2 findings table |
| `docs/PROJECT_DOCUMENTATION.md` | This document |

---

## 18. How to …

**Build the executable**
```powershell
cargo build --release
```
The result is `target\release\n8n2py.exe`.

**Migrate a workflow**
```powershell
n8n2py compile my_workflow.json -o my_project
```
Then read `my_project\migration_report.json`.

**Run the result**
```powershell
cd my_project; pip install -r requirements.txt; copy .env.example .env
```
```powershell
python main.py run
```

**Add support for a new node type**
1. Implement it in `runtime_py/runtime/nodes/<module>.py` as
   `async def fn(ctx, inputs, params, version, …) -> list[list[Item]]`.
2. If the type is new, map it to an op in `ir/builder.rs::op_for` and `KNOWN_OPS`.
3. Add a `Converter` entry in `backend/converters.rs` with the version range, packages and
   compile-time checks.
4. If it is a new runtime file, embed it in `backend/runtime_files.rs`.
5. Add a sample workflow and an end-to-end assertion in `tests/backend_e2e.rs`.

**Change the IR schema**
- Bump `IR_VERSION` in `lib.rs`.
- For a breaking change, add a step in `ir/migrations.rs`.
- Update the validator, and update ADR-007 or add a new ADR.


## Addendum (2026-12-14): gaps closed and accuracy survey

- **Added converters:** Stop and Error; Switch v1; Merge v1 and v2 modes; HTTP predefined credential types.
- **Results:** on the 24 workflows from c4snipes/n8n-transpiler, 21 now succeed (previously 9).
  See `docs/reviews/2026-12-14-vs-c4snipes-n8n-transpiler.md`.
- **Honesty fix:** any error diagnostic in the source workflow (e.g. a connection to a node that does
  not exist) now caps the status at `partial`. The report also says how many source nodes are not
  in the generated code.
- **Accuracy benchmark:** `examples/corpus_survey.rs` compiles a folder of real workflows and ranks
  the blockers. On the 600 most-viewed public n8n templates, 5 (0.8%) convert fully today.
  The largest blockers are Code-node JavaScript statements (34% of templates), AI nodes and SaaS
  integrations. The prioritised plan is in `docs/reviews/2026-12-14-corpus-survey.md`.


---

## Addendum: Phase 6 — Code-node JavaScript translator (2026-12-14)

**What:** Code nodes with full JavaScript (variables, if/else, all loop kinds, switch,
functions and closures, destructuring, spread, try/catch/throw, async/await, regex) are now
translated to Python. Design and reasons: `docs/decisions/ADR-010-code-node-translator.md`.

**Why this way:** a real parser plus a statement translator (not regex or text substitution)
keeps JavaScript's scoping, coercion and error behaviour; the runtime reproduces JS
semantics instead of using Python's, because Python's `+`, `==`, truthiness, sorting and
regex rules differ from JavaScript's.

**New files:** `src/jsxlate/{lexer,ast,parser,translate}.rs`, `runtime_py/runtime/jsbuiltins.py`,
`tools/differential/` (Node.js vs Python comparison), `tests/code_translation.rs`,
`tests/fixtures/code_snippets/` (22 snippets), `examples/js_survey.rs`.

**Results:**

| Measure | Before | After |
|---|---|---|
| Real Code-node snippets translated (617) | single `return` only | 583 (94.5%) |
| Templates blocked by Code nodes (of 600) | 203 | no longer in the top blockers |
| Templates fully convertible (of 600) | 5 (0.8%) | 7 (1.2%) |
| Differential tests vs Node.js | — | 22/22 identical |
| Rust tests | 78 | 97 |

The fully-convertible rate moved only a little because most templates that used Code nodes
also use AI, Google, Telegram or other integration nodes, which are still blocked.

**Limitations:** see ADR-010 (UTC local time, timers do not wait, `this.helpers` and
`$getWorkflowStaticData` refused, Python-language Code nodes refused). The downloaded
corpus snippets are translated and compiled but not executed.

**Next (Phase 7):** sandboxed validation, generated tests from IF/Switch conditions,
optional comparison against a real n8n run, and the rule-based repair loop.


---

## Addendum: full review after Phase 6 (2026-12-14)

An independent reviewer ran 213 probe snippets through Node.js and the translated Python.
16 defects were found and **all fixed**, each with a regression snippet in
`tests/fixtures/code_snippets/` (now 27, all identical to Node.js):

| # | Defect | Fix |
|---|---|---|
| 1 | Closures in `for (let i…; i++)` all saw the last value | loop-declared variables updated only by the loop header are captured per iteration |
| 2 | `["1","2"].map(parseInt)` crashed | native callbacks receive only the arguments they accept; `parseInt` radix 0 = 10 |
| 3 | `NaN`/`Infinity` positions crashed (`slice(0, Infinity)`) | ToIntegerOrInfinity everywhere |
| 4 | `indexOf`/`includes`/`startsWith`/`endsWith`/`lastIndexOf` ignored the position argument | implemented |
| 5 | `Object.keys` order (integer keys first) | JS own-key order for keys/values/entries/for…in |
| 6 | `toString(radix)` ignored | implemented (2–36) |
| 7 | `localeCompare` used code-point order | ICU-like collation (accents/case secondary, lowercase first) |
| 8 | `toFixed` at ≥ 1e21, NaN, Infinity | JS rules |
| 9 | `trim` whitespace set | JS whitespace set (incl. NBSP, BOM) |
| 11 | `(1).toPrecision` read as undefined | number methods readable; `toPrecision` implemented |
| 12 | `"x".repeat(-1)` returned "" | RangeError |
| 13 | large integral floats printed all digits | shortest round-trip digits |
| 14 | `Math.round(0.49999999999999994)` | exact rounding |
| 15 | global replace with empty matches | JavaScript's global-matching rules |
| 16 | differential harness mojibake | UTF-8 output |

Known and documented, not fixed: string indices are code points, not UTF-16 units, for
characters outside the BMP (emoji); a loop-body `let` that is reassigned after a closure
captures it.

## Addendum: Phase 7 — validation, sandbox, repair (2026-12-14)

Design: `docs/decisions/ADR-011-validation-sandbox-repair.md`.

- **Sandbox:** working copy, scrubbed environment, network/DNS/process guard, Windows Job
  Object limits (1 GiB, 4 processes), time limit. New `sandbox` line in every report.
- **Branch-coverage tests:** generated per IF/Filter/Switch node from its own conditions;
  the expected branch is computed by the compiler, independently of the runtime.
  Mutation check: breaking `>` in the runtime is caught.
- **Secret scan:** `no_secrets` check on every compile.
- **Repair loop:** `--max-repairs N` (default 2); rules `disable_optimizations` and (with
  `--allow-stubs`) `stub_failing_nodes`; `correction_history` in the report.
- **Placeholder input:** JavaScript errors on made-up trigger input → *unverified*.

| Measure | Result |
|---|---|
| Rust tests | 102 passing (was 97) |
| Python runtime tests | 29 passing |
| Code snippets vs Node.js | 27/27 identical |
| 29 known workflows (ours + c4snipes) | 25 success, 1 unverified, 3 blocked (unchanged; no regressions) |

**Not done in Phase 7:** comparison against a real n8n execution (needs a running n8n and
API access). It remains listed under `not_verified` in every report.

**Next (Phase 8):** local UI served by the Rust exe.


## Addendum: Phase 8 — local web UI (2026-12-14)

Design: `docs/decisions/ADR-012-local-ui.md`.

```powershell
n8n2py.exe            # same as: n8n2py.exe ui  (opens http://127.0.0.1:8642/)
n8n2py.exe ui --port 9000 --no-browser
```

What the page does, top to bottom:
1. **Workflow** – drop or choose an exported n8n `.json`.
2. **Structure and compatibility** – graph (from the export's node positions, coloured by
   status), node table (type, version, IR operation, status, problems), diagnostics.
3. **Migrate** – options: optimizations, validation, allow stubs, repair attempts.
4. **Progress** – each compiler stage lights up as it runs; a timed event log.
5. **Validation and tests** – every check (secret scan, syntax, lint, imports, tests,
   sandbox), repair attempts, the "not verified" list, downloads (ZIP, report).
6. **Generated code** – file list and code preview.

Why no FastAPI/React: the UI is part of the single Rust exe; no Python or Node is needed to
run it (Python is still used only to validate generated projects).

Pipeline change: `pipeline::compile_to_dir_with` and `validate::validate_with` take a
progress callback; the CLI uses the silent versions.

| Measure | Result |
|---|---|
| Rust tests | 107 passing (+3 server integration tests over real TCP, +2 unit) |
| Browser check | uploaded the loop/Code/Merge sample in the built-in browser: all stages, SUCCESS, 6 checks passed, 37 files browsable |
| ZIP | opened by Python's `zipfile` with no CRC errors |

**Next (Phase 9):** packaging — release build settings, single-exe smoke test on a clean
folder, version info.


## Addendum: AI nodes and second prior-art search (2026-12-14)

The user asked to cover "everything n8n can do", including API and agentic-AI workflows.
Measured on 600 real n8n templates, AI nodes were the largest blocker (AI Agent in 214,
Chat Trigger in 84, LLM Chain in 53, OpenAI in 60).

- **AI support** (design: `docs/decisions/ADR-013-ai-nodes.md`): Chat Trigger, AI Agent with
  tool calling and memory, Basic LLM Chain, OpenAI message, Information Extractor, Text
  Classifier, Sentiment Analysis; models from OpenAI, Azure, OpenRouter, Groq, DeepSeek,
  Mistral, xAI, Ollama, Anthropic, Gemini; Simple Memory; Structured / Item List /
  Auto-fixing parsers; Calculator, Think, Wikipedia tools. The compiler stays deterministic;
  the generated code calls the provider API, as n8n does.
- **IR 1.3**: `attachments` for AI sub-connections; node kind `sub`.
- **Second prior-art search**: `docs/reviews/2026-12-14-more-prior-art.md`.

| Measure | Before | After |
|---|---|---|
| 600 real templates fully convertible | 7 | 12 |
| AI Agent / Chat Trigger / LLM Chain in the top blockers | yes | no |
| Python runtime tests | 29 | 41 (+12 AI protocol tests) |
| Rust tests | 107 | 107 (2 updated for IR 1.3) |
| Our + c4snipes workflows | 25 success, 1 unverified, 3 blocked | same, plus the new AI sample (unverified: model output needed) |

**Remaining top blockers** (templates affected): Google Sheets 102, Google Drive 69,
Aggregate 65, Telegram 64, Gmail 62, untranslatable expressions 59, Extract from File 50,
Execute Workflow Trigger 67, Form Trigger 43, RAG nodes (loaders, splitters, embeddings,
vector stores) 40+, Respond to Webhook 58, HTML 26, Limit 23.


## Addendum: service APIs and the self-update loop (2026-12-14)

Design: `docs/decisions/ADR-014-service-apis-and-self-update.md`.

- **Service APIs** (`runtime/nodes/services.py`): Google Sheets, Google Drive, Gmail,
  Telegram, Send Email (SMTP), Slack, calling each service's REST API directly.
- **Self-update for coding agents**: `n8n2py coverage`, `tools/n8n_sync.py`,
  `docs/n8n_sync/GAPS.md`, and `AGENTS.md` / `CLAUDE.md` with the step-by-step loop.

| Measure | Before | After |
|---|---|---|
| 600 real templates fully convertible | 12 | 28 |
| Python runtime tests | 41 | 54 (+13 service-API tests) |
| Our + c4snipes workflows | 25 success, 2 unverified, 3 blocked | 25 success, 3 unverified, 2 blocked (Slack workflow now compiles; unverified because it calls Slack) |

First sync against n8n 2.50.11: 573 node types; n8n2py converts 45; 17 supported types have
newer versions in n8n (HTTP Request 4.3–4.5, Webhook 2.2–2.3, IF/Filter 2.3–2.4, Set 3.5,
Switch 3.3–3.5, Merge 3.2–3.3, AI Agent 3.0–3.1, OpenAI 2.x, Slack 2.4–2.7, and others).

## Addendum (2026-12-15): node versions up to n8n 2.50.11
All node types the compiler converts now handle their newest versions in n8n 2.50.11
(`tools/n8n_sync.py` reports 0 missing). Each version's behaviour was read from n8n's source and
either reproduced or refused at compile time. Seven older behaviour bugs were found and fixed, and
Webhook / Chat Trigger nodes with authentication are now refused because the generated server
does not check it. Details: `docs/decisions/ADR-015-n8n-2-50-node-versions.md`.
Tests: 111 Rust, 79 Python.

## Addendum (2026-12-15): transform nodes
Added Aggregate, Limit, Sort, Remove Duplicates and Summarize, with a runtime module that
reproduces lodash and JavaScript `Map`/object behaviour (`runtime/lodash.py`). New tool
`tools/n8n_node_tests.py` checks our runtime against the test workflows n8n ships with its
nodes: 8 of 8 pass. Fully convertible templates: 32 of 600. Details:
`docs/decisions/ADR-016-transform-nodes.md`.

## Addendum (2026-12-15): Respond to Webhook
Webhook workflows that answer through Respond to Webhook nodes now migrate. The generated server
answers as soon as the Respond node runs and lets the workflow finish, as n8n does. Fully
convertible templates: 38 of 600. Details: `docs/decisions/ADR-017-respond-to-webhook.md`.

## Addendum (2026-12-15): File and HTML nodes; flowchart and blocks views
Extract from File, Convert to File and HTML now migrate, checked against n8n's own test
workflows (ADR-018). The UI shows each workflow as a flowchart and as blocks (both drawn in Rust), linked,
with the generated Python of the selected node beside them (ADR-019).
