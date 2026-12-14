# Compiler design

## 1. Frontend
### Expressions
n8n parameter strings beginning with `=` are templates: literal text interleaved with `{{ js }}`.
- **Lexer**: splits template segments, then tokenizes JS: identifiers (incl. `$json`, `$node`,
  `$input`, `$items`, `$now`, `$today`, `$env`, `$vars`, `$execution`, `$workflow`,
  `$runIndex`, `$itemIndex`, `$(...)`), numbers, strings, template literals, operators, punctuation.
- **Parser** (Pratt): member/index access, optional chaining, calls, unary/binary/logical,
  ternary, arrays, objects, arrow functions (for map/filter).
- Output: target-independent expression AST. Unknown construct → `Opaque` node + diagnostic.
- Extracted references: `$json.a.b` → (current item, path); `$node["X"].json` / `$('X').item.json`
  → cross-node dependency on X (feeds data-flow + implicit ordering checks).

### AST types (Rust structs, serde)
`WorkflowNode{id,name,type,type_version,position,parameters,credentials,disabled,
on_error,retry_on_fail,max_tries,wait_between_tries,always_output_data,execute_once,notes}`,
`WorkflowConnection{source,source_output,target,target_input,kind="main"}`,
`WorkflowParameter{path,value:Literal|WorkflowExpression}`, `WorkflowTrigger`, `WorkflowSettings`.

### Symbol table
Node name ↔ id, ports, expression symbols referenced, credential refs (type + name only — never
secret values), declared outputs per node.

### Semantic analysis (diagnostics: error / warning / info, each with node + param path)
Duplicate names/ids · connections to unknown nodes · unconnected non-trigger nodes · no trigger ·
unknown node types/versions · expression refs to missing nodes · refs to nodes that cannot have run
before the referencing node · cycles: allowed when they pass through a loop-capable node
(SplitInBatches/Loop Over Items) or are otherwise flagged as warning, never auto-rejected.

## 2. IR v1
```
IRWorkflow  { ir_version, meta{name,id,source_hash}, settings{execution_order, timezone,
              error_workflow}, nodes[IRNode], edges[IREdge], triggers[id], credentials[CredRef],
              diagnostics[] }
IRNode      { id, name, kind: trigger|action|condition|transform|flow|integration|unsupported,
              op: "trigger.manual"|"http.request"|"flow.if"|..., source{n8n_type,type_version},
              params: {str: IRValue}, inputs: int, outputs: [label],
              error_policy: stop|continue_regular|continue_error_output,
              retry: {enabled,max_tries,wait_ms}, flags{disabled,always_output_data,execute_once} }
IRValue     = Const(value) | Expr(expr_ast) | Template([str|Expr]) | CredRef(type,name) | Opaque(js)
IREdge      { src, src_output, dst, dst_input }
```
- Validator: referential integrity, port arity, known `op`, no secrets in `Const`.
- Versioning: semver `ir_version`; `ir/migrations.py` upgrades older IR documents.
- IR knows nothing about Python.

## 3. Analysis
- **CFG**: petgraph `StableDiGraph`, edge attrs = ports. Reachability from triggers;
  SCCs = loops; merge points (nodes with >1 input) recorded.
- **Data-flow**: per node, item stream in/out; def-use of cross-node references.
- **Types**: lattice `Unknown` ⊒ {Object, Array, String, Number, Boolean, Null, Binary};
  Set/HTTP/etc. declare output shapes where known; incompatibilities → warnings.
- **Dependencies**: external integrations, required credentials, python packages, safe order.

## 4. Optimization (each pass: pure function IR → IR, unit-tested, `--no-opt` disables all)
Dead-node elimination (unreachable and unreferenced) · NoOp elision · constant folding of pure
expressions (excludes `$now`, `$env`, `Math.random`, …) · expression simplification ·
redundant pure-Set dedupe · repeated-expression helper extraction · graph tidy (no reordering
that changes observable order).

## 5. Execution semantics preserved by the generated runtime
Items model `Item{json, binary, paired_item}`; node = `async run(ctx, inputs: list[list[Item]])
-> list[list[Item]]`. Engine reproduces n8n `executionOrder: v1` (depth-first per branch, by
output index then canvas position) and legacy; disabled nodes pass through; `alwaysOutputData`;
`executeOnce`; `onError` (stop / continue / error output); `retryOnFail`; Merge waits for inputs;
SplitInBatches loop with `done`/`loop` outputs.

## 6. Backend
- **Converter contract**
  ```rust
  pub trait NodeConverter: Send + Sync {
      fn n8n_type(&self) -> &'static str;
      fn versions(&self) -> VersionRange;
      fn ir_op(&self) -> &'static str;
      fn category(&self) -> Category;
      fn to_ir(&self, node: &WorkflowNode, ctx: &mut BuildCtx) -> Result<IrNode, Diagnostic>;
      fn emit(&self, node: &IrNode, ctx: &mut GenCtx) -> PyModule; // one node module
      fn requirements(&self, node: &IrNode) -> BTreeSet<String>;
  }
  ```
  Registered in `ConverterRegistry` (static table), selected by (type, version).
- **Priority set**: Manual Trigger, Webhook, Schedule Trigger, HTTP Request, IF, Switch,
  Set/Edit Fields, Code, Merge, Loop Over Items, Split Out, Filter, Wait, NoOp, then
  Postgres/MySQL, Slack, Email (SMTP), Google Sheets, etc.
- Codegen builds an internal Python syntax tree, prints it deterministically, then checks with `python -m py_compile` and `ruff format`.
- Every generated function carries `# n8n-node: <id>` and a line→node source map for repair.
- Credentials → `os.environ["N8N_CRED_<TYPE>_<NAME>_<FIELD>"]`; `.env.example` lists keys only.

## 7. Validation & repair
- Static: `compile()`, import of every module, ruff, mypy (non-blocking warnings).
- Generated tests: per-node unit tests; workflow tests per branch path (inputs derived from IF/
  Switch conditions and boundaries); error-path tests; pinData-based I/O equivalence.
- Sandbox: subprocess, temp copy, scrubbed env, socket blocked via injected `sitecustomize`,
  HTTP served by a local mock, time/memory limits.
- Optional live equivalence: if `N8N_URL` + `N8N_API_KEY` are set, execute the original in n8n
  with identical inputs and mocked endpoints; compare outputs, branch path, errors.
- Repair: failure → node (source map) → rule catalogue (e.g. fall back to runtime expression
  evaluator, disable opt pass for node, conservative converter variant) → recompile → retest;
  `--max-repairs` (default 3); each attempt in `correction_history`.

## 8. migration_report.json
`{ compiler_version, ir_version, workflow, nodes:[{id,name,type,version,status:
converted|unsupported|partial, converter, diagnostics}], optimizations_applied, tests:{passed,
failed,skipped}, equivalence:{verified:[…], unverified:[…], method}, correction_history, outcome }`
