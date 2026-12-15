//! Python backend: turns (optimized) IR into a runnable Python project.
//!
//! Layout of a generated project:
//! ```text
//! main.py                 CLI: run once / serve webhooks + schedules
//! workflow/graph.py       nodes, edges, triggers (execution graph)
//! workflow/nodes/node_<id>.py   one module per node: PARAMS + async run()
//! workflow/helpers.py     shared expressions (only when extracted)
//! runtime/                n8n execution semantics (only the modules the workflow needs)
//! tests/                  generated end-to-end tests (mocked I/O, no network)
//! requirements.txt  .env.example  credentials.example.json  README.md  migration_report.json
//! ```

pub mod converters;
pub mod py;
pub mod pyexpr;
pub mod runtime_files;
pub mod values;

use crate::frontend::ast::TriggerKind;
use crate::ir::{IrNode, IrValue, IrWorkflow, NodeKind};
use crate::jsxlate::translate::{translate, Mode};
use converters::Converter;
use py::{name, Py, Stmt};
use pyexpr::ExprTranslator;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use values::{json_to_py, Lowering, Untranslatable};

#[derive(Debug, Clone, Default)]
pub struct BackendOptions {
    /// Generate `NotImplementedError` stubs for unsupported nodes instead of failing.
    pub allow_stubs: bool,
    /// Node ids the repair loop replaced by stubs (with the reason), after validation showed
    /// their generated code fails. Only used together with `allow_stubs`.
    pub force_stub: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum NodeStatus {
    Converted,
    /// Converted, but some parameter values could not be translated (raise at runtime).
    Partial,
    /// No converter; a stub that raises NotImplementedError was generated.
    Stub,
    /// No converter and stubs not allowed: blocks generation.
    Unsupported,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeReport {
    pub id: String,
    pub name: String,
    pub n8n_type: String,
    pub type_version: f64,
    pub op: String,
    pub status: NodeStatus,
    pub module: String,
    pub problems: Vec<String>,
    /// Converted, but the output is known not to match n8n exactly (e.g. PDF text extraction
    /// by a different library). The migration cannot be reported as SUCCESS.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub differences: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Generated {
    /// Relative path (forward slashes) → file content.
    pub files: BTreeMap<String, String>,
    pub nodes: Vec<NodeReport>,
    pub packages: BTreeSet<&'static str>,
    pub env_keys: Vec<String>,
}

impl Generated {
    pub fn blocking(&self) -> Vec<&NodeReport> {
        self.nodes.iter().filter(|n| matches!(n.status, NodeStatus::Unsupported)).collect()
    }
}

/// Credential fields per n8n credential type (env var suffixes).
pub fn credential_fields(cred_type: &str) -> &'static [&'static str] {
    match cred_type {
        "httpHeaderAuth" | "httpQueryAuth" => &["NAME", "VALUE"],
        "httpBasicAuth" => &["USER", "PASSWORD"],
        "httpBearerAuth" => &["TOKEN"],
        "openAiApi" | "openRouterApi" | "groqApi" | "deepSeekApi" | "mistralCloudApi" | "xAiApi" | "anthropicApi" | "googlePalmApi" => {
            &["APIKEY"]
        }
        "azureOpenAiApi" => &["APIKEY", "RESOURCENAME", "APIVERSION"],
        "ollamaApi" => &["BASEURL"],
        "googleSheetsOAuth2Api" | "googleDriveOAuth2Api" | "gmailOAuth2" | "googleOAuth2Api" => {
            &["ACCESSTOKEN", "CLIENTID", "CLIENTSECRET", "REFRESHTOKEN"]
        }
        "googleApi" | "slackApi" | "slackOAuth2Api" => &["ACCESSTOKEN"],
        "telegramApi" => &["ACCESSTOKEN", "BASEURL"],
        "smtp" => &["HOST", "PORT", "USER", "PASSWORD", "SECURE"],
        _ => &["VALUE"],
    }
}

pub fn module_name(id: &str) -> String {
    format!("node_{id}")
}

fn enum_str<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()
}

/// Generate the project. Unsupported nodes are reported; with `allow_stubs` they become stubs.
pub fn generate(ir: &IrWorkflow, opts: &BackendOptions) -> Generated {
    let mut g = Generated::default();
    let helpers = helper_table(ir);
    let mut used_modules: BTreeSet<&'static str> = BTreeSet::new();

    for n in &ir.nodes {
        let module = module_name(&n.id);
        let (status, problems, code) = emit_node(ir, n, &helpers, opts, &mut used_modules, &mut g.packages);
        g.files.insert(format!("workflow/nodes/{module}.py"), code);
        g.nodes.push(NodeReport {
            id: n.id.clone(),
            name: n.name.clone(),
            n8n_type: n.source.n8n_type.clone(),
            type_version: n.source.type_version,
            op: n.op.clone(),
            differences: if status == NodeStatus::Converted { converters::known_differences(n) } else { vec![] },
            status,
            module,
            problems,
        });
    }
    g.files.insert("workflow/__init__.py".into(), "\"\"\"Migrated n8n workflow.\"\"\"\n".into());
    g.files.insert("workflow/nodes/__init__.py".into(), String::new());
    if !helpers.is_empty() {
        g.files.insert("workflow/helpers.py".into(), helpers_module(ir, &helpers));
    }
    g.files.insert("workflow/graph.py".into(), graph_module(ir, &g.nodes));
    runtime_files::add(&mut g.files, &used_modules, &ir.triggers);
    g.env_keys = env_keys(ir);
    add_project_files(ir, &mut g);
    g
}

/// Shared expressions that translate cleanly → helper function name, keyed by serialized AST.
fn helper_table(ir: &IrWorkflow) -> BTreeMap<String, String> {
    ir.shared_exprs
        .iter()
        .filter(|s| ExprTranslator::new().expr(&s.expr).is_ok())
        .map(|s| (serde_json::to_string(&s.expr).unwrap_or_default(), s.id.clone()))
        .collect()
}

fn helpers_module(ir: &IrWorkflow, helpers: &BTreeMap<String, String>) -> String {
    let mut st = vec![
        Stmt::Docstring("Expressions used by several nodes, extracted once (optimizer pass `extract_helpers`).".into()),
        Stmt::FromImport("runtime".into(), vec!["jsobjects as O".into(), "jsvalues as J".into()]),
        Stmt::Blank,
    ];
    for s in &ir.shared_exprs {
        if !helpers.values().any(|h| h == &s.id) {
            continue;
        }
        let body = ExprTranslator::new().expr(&s.expr).expect("filtered above");
        let uses: Vec<String> = s.uses.iter().map(|(n, p)| format!("{n}.{p}")).collect();
        st.push(Stmt::Blank);
        st.push(Stmt::Def {
            name: s.id.clone(),
            params: vec!["c".into()],
            body: vec![Stmt::Docstring(format!("Used by: {}", uses.join(", "))), Stmt::Return(body)],
        });
    }
    py::module(&st) + "\n"
}

#[allow(clippy::too_many_arguments)]
fn emit_node(
    ir: &IrWorkflow,
    n: &IrNode,
    helpers: &BTreeMap<String, String>,
    opts: &BackendOptions,
    used: &mut BTreeSet<&'static str>,
    packages: &mut BTreeSet<&'static str>,
) -> (NodeStatus, Vec<String>, String) {
    let header = format!(
        "Node '{}' — {} v{} → {}.\n\nGenerated by n8n2py {} from IR {}. Do not edit by hand; recompile instead.",
        n.name,
        n.source.n8n_type,
        n.source.type_version,
        n.op,
        crate::VERSION,
        ir.ir_version
    );
    let mut low = Lowering::new(helpers);
    let params = low.params(&n.params);
    let conv = converters::lookup(n);
    if let Some(reason) = opts.force_stub.get(&n.id) {
        return finish_unsupported(n, &header, &params, &low, opts, format!("replaced by a stub by the repair loop: {reason}"));
    }
    let mut extra: Vec<Stmt> = vec![];
    let (mut status, mut problems, body): (NodeStatus, Vec<String>, Vec<Stmt>) = match conv {
        Ok(c) => {
            if !c.module.is_empty() {
                used.insert(c.module);
            }
            packages.extend(c.packages.iter().copied());
            let body = if n.kind == NodeKind::Sub {
                vec![Stmt::Raise(py::call(
                    name("RuntimeError"),
                    vec![py::s("AI sub-node: configures the node it is connected to and is never run on its own")],
                ))]
            } else if n.kind == NodeKind::Trigger {
                vec![
                    Stmt::Comment("Triggers start executions; the engine emits their items directly.".into()),
                    Stmt::Return(name("inputs")),
                ]
            } else if n.op == "data.code" {
                match code_body(n) {
                    Ok((module, stmts)) => {
                        extra = module;
                        stmts
                    }
                    Err(e) => return finish_unsupported(n, &header, &params, &low, opts, e),
                }
            } else {
                converters::run_body(c, n)
            };
            (NodeStatus::Converted, vec![], body)
        }
        Err(reason) => return finish_unsupported(n, &header, &params, &low, opts, reason),
    };
    if !low.problems.is_empty() {
        problems.extend(low.problems.iter().map(describe));
        if opts.allow_stubs {
            status = NodeStatus::Partial;
        } else {
            status = NodeStatus::Unsupported;
        }
    }
    let code = node_module(&header, &params, &low, n, conv.ok(), extra, body);
    (status, problems, code)
}

fn describe(u: &Untranslatable) -> String {
    format!("parameter '{}' = {:?}: {}", u.path, u.src, u.reason)
}

fn finish_unsupported(
    n: &IrNode,
    header: &str,
    params: &Py,
    low: &Lowering,
    opts: &BackendOptions,
    reason: String,
) -> (NodeStatus, Vec<String>, String) {
    let mut problems = vec![reason.clone()];
    problems.extend(low.problems.iter().map(describe));
    let status = if opts.allow_stubs { NodeStatus::Stub } else { NodeStatus::Unsupported };
    let code = node_module(header, params, low, n, None, vec![], converters::stub_body(n, &reason));
    (status, problems, code)
}

fn node_module(
    header: &str,
    params: &Py,
    low: &Lowering,
    n: &IrNode,
    conv: Option<&Converter>,
    extra: Vec<Stmt>,
    body: Vec<Stmt>,
) -> String {
    let body_src = py::module(&body) + &py::module(&extra);
    let params_src = params.render();
    let mut st = vec![Stmt::Docstring(header.into()), Stmt::FromImport("__future__".into(), vec!["annotations".into()]), Stmt::Blank];
    let uses_j = params_src.contains("J.") || body_src.contains("J.");
    let uses_o = params_src.contains("O.") || body_src.contains("O.");
    let mut rt = vec![];
    if uses_o {
        rt.push("jsobjects as O");
    }
    if uses_j {
        rt.push("jsvalues as J");
    }
    if !rt.is_empty() {
        st.push(Stmt::FromImport("runtime".into(), rt.iter().map(|s| s.to_string()).collect()));
    }
    let mut pnames = vec![];
    for (flag, nm) in [(low.uses.e, "E"), (low.uses.opaque, "Opaque"), (low.uses.secret, "Secret"), (low.uses.t, "T")] {
        if flag {
            pnames.push(nm.to_string());
        }
    }
    if !pnames.is_empty() {
        st.push(Stmt::FromImport("runtime.params".into(), pnames));
    }
    if let Some(c) = conv {
        if !c.module.is_empty() && n.kind != NodeKind::Trigger && n.kind != NodeKind::Sub {
            st.push(Stmt::FromImport("runtime.nodes".into(), vec![c.module.into()]));
        }
    }
    if params_src.contains("H.") || body_src.contains("H.") {
        st.push(Stmt::FromImport("workflow".into(), vec!["helpers as H".into()]));
    }
    if let Some(notes) = &n.notes {
        st.push(Stmt::Blank);
        st.push(Stmt::Comment(format!("n8n notes: {notes}")));
    }
    st.push(Stmt::Blank);
    st.push(Stmt::Assign("PARAMS".into(), params.clone()));
    st.push(Stmt::Blank);
    st.push(Stmt::Blank);
    if !extra.is_empty() {
        st.extend(extra);
        st.push(Stmt::Blank);
        st.push(Stmt::Blank);
    }
    st.push(Stmt::AsyncDef { name: "run".into(), params: vec!["ctx".into(), "inputs".into()], body });
    py::module(&st) + "\n"
}

/// Code node: the JavaScript is translated to a module-level `async def body(c)` (plus
/// compiled regex constants); `run` hands it to the runtime's Code-node driver.
fn code_body(n: &IrNode) -> Result<(Vec<Stmt>, Vec<Stmt>), String> {
    let mode = converters::const_str(n, "mode").unwrap_or("runOnceForAllItems").to_string();
    let lang = converters::const_str(n, "language").unwrap_or("javaScript");
    if lang != "javaScript" {
        return Err(format!("Code node language '{lang}' is not supported (only JavaScript is translated)"));
    }
    let key = if n.source.type_version < 2.0 { "functionCode" } else { "jsCode" };
    let src = match n.param("jsCode").or_else(|| n.param(key)) {
        Some(IrValue::Const { v: Value::String(s) }) => s.clone(),
        None => return Err("Code node has no JavaScript".into()),
        _ => return Err("Code node JavaScript must be a constant".into()),
    };
    let jmode = if mode == "runOnceForEachItem" { Mode::EachItem } else { Mode::AllItems };
    let t = translate(&src, jmode).map_err(|e| format!("Code node: {e}"))?;
    let mut module = vec![Stmt::Comment("Translated from the Code node's JavaScript (see the n8n workflow for the original).".into())];
    module.extend(t.module);
    let run = vec![Stmt::Return(Py::Await(Box::new(py::mcall(
        "data",
        "code",
        vec![name("ctx"), name("inputs"), name("PARAMS"), py::num(n.source.type_version), name("body"), py::s(&mode)],
    ))))];
    Ok((module, run))
}

fn trigger_entry(n: &IrNode, kind: TriggerKind) -> Py {
    let kind_s = match kind {
        TriggerKind::Manual => "manual",
        TriggerKind::Webhook => "webhook",
        TriggerKind::Schedule => "schedule",
        TriggerKind::Chat => "chat",
        _ => "other",
    };
    let mut kv = vec![(py::s("kind"), py::s(kind_s)), (py::s("disabled"), Py::Bool(n.flags.disabled))];
    let c = |p: &str| converters::const_str(n, p).map(String::from);
    match kind {
        TriggerKind::Webhook => {
            kv.push((py::s("method"), py::s(&c("httpMethod").unwrap_or_else(|| "GET".into()))));
            kv.push((py::s("path"), py::s(&c("path").unwrap_or_default())));
            kv.push((py::s("response_mode"), py::s(&c("responseMode").unwrap_or_else(|| "onReceived".into()))));
            let code = match n.param("options") {
                Some(IrValue::Map { entries }) => entries.iter().find(|e| e.name == "responseCode").and_then(|e| match &e.value {
                    IrValue::Const { v } => v.as_i64(),
                    _ => None,
                }),
                _ => None,
            };
            kv.push((py::s("response_code"), Py::Int(code.unwrap_or(200))));
        }
        TriggerKind::Schedule => {
            let rule = match n.param("rule") {
                Some(v) => const_json(v),
                None => json!({}),
            };
            kv.push((py::s("rule"), json_to_py(&rule)));
        }
        _ => {}
    }
    Py::Dict(kv)
}

/// Constant IR value as JSON (callers check constness first).
pub fn const_json(v: &IrValue) -> Value {
    match v {
        IrValue::Const { v } => v.clone(),
        IrValue::List { items } => Value::Array(items.iter().map(const_json).collect()),
        IrValue::Map { entries } => Value::Object(entries.iter().map(|e| (e.name.clone(), const_json(&e.value))).collect()),
        _ => Value::Null,
    }
}

fn graph_module(ir: &IrWorkflow, nodes: &[NodeReport]) -> String {
    let mut st = vec![
        Stmt::Docstring(format!("Execution graph of workflow '{}' (n8n2py {}, IR {}).", ir.meta.name, crate::VERSION, ir.ir_version)),
        Stmt::FromImport("__future__".into(), vec!["annotations".into()]),
        Stmt::Blank,
        Stmt::FromImport("runtime.engine".into(), vec!["NodeSpec".into(), "Workflow".into()]),
    ];
    let mods: Vec<String> = nodes.iter().map(|n| n.module.clone()).collect();
    for chunk in mods.chunks(6) {
        st.push(Stmt::FromImport("workflow.nodes".into(), chunk.to_vec()));
    }
    st.push(Stmt::Blank);
    let mut entries = vec![];
    for n in &ir.nodes {
        let kw = |k: &str, v: Py| (k.to_string(), v);
        let spec = Py::Call(
            Box::new(name("NodeSpec")),
            vec![],
            vec![
                kw("id", py::s(&n.id)),
                kw("name", py::s(&n.name)),
                kw("type", py::s(&n.source.n8n_type)),
                kw("version", py::num(n.source.type_version)),
                kw("run", py::attr(name(&module_name(&n.id)), "run")),
                kw("outputs", Py::List(n.outputs.iter().map(|o| py::s(o)).collect())),
                kw("inputs", Py::Int(n.inputs as i64)),
                kw("disabled", Py::Bool(n.flags.disabled)),
                kw("execute_once", Py::Bool(n.flags.execute_once)),
                kw("always_output_data", Py::Bool(n.flags.always_output_data)),
                kw("on_error", py::s(&enum_str(&n.error_policy))),
                kw(
                    "retry",
                    Py::Dict(vec![
                        (py::s("enabled"), Py::Bool(n.retry.enabled)),
                        (py::s("max_tries"), Py::Int(n.retry.max_tries as i64)),
                        (py::s("wait_ms"), Py::Int(n.retry.wait_ms as i64)),
                    ]),
                ),
                kw("credentials", Py::List(n.credentials.iter().map(|c| py::s(c)).collect())),
                kw("position", Py::Tuple(vec![py::num(n.source.position.0), py::num(n.source.position.1)])),
                kw("params", py::attr(name(&module_name(&n.id)), "PARAMS")),
            ],
        );
        entries.push((py::s(&n.id), spec));
    }
    st.push(Stmt::Assign("NODES".into(), Py::Dict(entries)));
    st.push(Stmt::Blank);
    let edges = ir
        .edges
        .iter()
        .map(|e| Py::Tuple(vec![py::s(&e.src), Py::Int(e.src_output as i64), py::s(&e.dst), Py::Int(e.dst_input as i64)]))
        .collect();
    st.push(Stmt::Assign("EDGES".into(), Py::List(edges)));
    st.push(Stmt::Blank);
    let triggers = ir.triggers.iter().filter_map(|t| ir.node(&t.node).map(|n| (py::s(&n.id), trigger_entry(n, t.kind)))).collect();
    st.push(Stmt::Assign("TRIGGERS".into(), Py::Dict(triggers)));
    st.push(Stmt::Comment("Nodes generated as NotImplementedError stubs (not migrated).".into()));
    let stubs: Vec<Py> = nodes.iter().filter(|n| matches!(n.status, NodeStatus::Stub)).map(|n| py::s(&n.id)).collect();
    st.push(Stmt::Assign("STUBS".into(), Py::Call(Box::new(name("frozenset")), vec![Py::List(stubs)], vec![])));
    st.push(Stmt::Blank);
    st.push(Stmt::Assign(
        "WORKFLOW".into(),
        Py::Call(
            Box::new(name("Workflow")),
            vec![name("NODES"), name("EDGES")],
            vec![
                ("execution_order".into(), py::s(&enum_str(&ir.settings.execution_order))),
                ("attachments".into(), attachments_py(ir)),
                (
                    "meta".into(),
                    Py::Dict(vec![
                        (py::s("name"), py::s(&ir.meta.name)),
                        (py::s("n8n_id"), ir.meta.n8n_id.as_deref().map(py::s).unwrap_or(Py::None)),
                        (py::s("source_hash"), py::s(&ir.meta.source_hash)),
                    ]),
                ),
            ],
        ),
    ));
    py::module(&st) + "\n"
}

/// `{parent: {kind: [sub-node ids in slot order]}}`.
fn attachments_py(ir: &IrWorkflow) -> Py {
    type Slots<'a> = BTreeMap<&'a str, Vec<(usize, &'a str)>>;
    let mut m: BTreeMap<&str, Slots> = BTreeMap::new();
    for a in &ir.attachments {
        if ir.node(&a.src).is_some() && ir.node(&a.dst).is_some() {
            m.entry(&a.dst).or_default().entry(&a.kind).or_default().push((a.index, &a.src));
        }
    }
    Py::Dict(
        m.into_iter()
            .map(|(dst, kinds)| {
                let inner = kinds
                    .into_iter()
                    .map(|(k, mut v)| {
                        v.sort();
                        (py::s(k), Py::List(v.into_iter().map(|(_, s)| py::s(s)).collect()))
                    })
                    .collect();
                (py::s(dst), Py::Dict(inner))
            })
            .collect(),
    )
}

fn env_keys(ir: &IrWorkflow) -> Vec<String> {
    let mut keys: Vec<String> = ir.secrets.iter().map(|s| s.key.clone()).collect();
    for c in &ir.credentials {
        for f in credential_fields(&c.cred_type) {
            keys.push(format!("{}_{f}", c.key));
        }
    }
    keys
}

fn add_project_files(ir: &IrWorkflow, g: &mut Generated) {
    let f = &mut g.files;
    f.insert("main.py".into(), runtime_files::MAIN.into());
    f.insert("tests/__init__.py".into(), String::new());
    f.insert("tests/conftest.py".into(), runtime_files::CONFTEST.into());
    f.insert("tests/test_workflow.py".into(), runtime_files::TEST_WORKFLOW.into());
    f.insert("tests/fixtures.json".into(), serde_json::to_string_pretty(&test_fixtures(ir, &g.env_keys)).unwrap_or_default() + "\n");
    f.insert("pytest.ini".into(), "[pytest]\npythonpath = .\ntestpaths = tests\naddopts = -p no:cacheprovider\n".into());

    let mut req = String::from("# Runtime dependencies of the migrated workflow.\n");
    for p in &g.packages {
        req.push_str(match *p {
            "httpx" => "httpx>=0.27\n",
            "fastapi" => "fastapi>=0.110\n",
            "uvicorn" => "uvicorn>=0.29\n",
            other => other,
        });
    }
    f.insert("requirements.txt".into(), req);
    f.insert("requirements-dev.txt".into(), "-r requirements.txt\npytest>=8\n".into());

    let mut env = String::from("# Copy to .env and fill in. Never commit real values.\n");
    for s in &ir.secrets {
        env.push_str(&format!("# literal secret from node '{}' parameter '{}'\n{}=\n", s.node, s.param, s.key));
    }
    for c in &ir.credentials {
        env.push_str(&format!("# n8n credential '{}' ({}) used by: {}\n", c.name, c.cred_type, c.used_by.join(", ")));
        for fl in credential_fields(&c.cred_type) {
            env.push_str(&format!("{}_{fl}=\n", c.key));
        }
    }
    f.insert(".env.example".into(), env);
    let creds: serde_json::Map<String, Value> = ir
        .credentials
        .iter()
        .map(|c| (c.key.clone(), Value::Object(credential_fields(&c.cred_type).iter().map(|fl| (fl.to_lowercase(), json!(""))).collect())))
        .collect();
    f.insert("credentials.example.json".into(), serde_json::to_string_pretty(&creds).unwrap_or_default() + "\n");
    f.insert(".gitignore".into(), ".env\ncredentials.json\n__pycache__/\n*.pyc\n.venv/\n".into());
}

const SERVICE_OPS: &[&str] = &[
    "integration.google_sheets",
    "integration.google_drive",
    "integration.gmail",
    "integration.telegram",
    "integration.email_send",
    "integration.slack",
];

fn test_fixtures(ir: &IrWorkflow, env_keys: &[String]) -> Value {
    let mut triggers = serde_json::Map::new();
    let synthetic: Vec<Value> =
        ir.triggers.iter().filter(|t| ir.pin_data.get(&t.node).is_none_or(|r| r.is_empty())).map(|t| json!(t.node)).collect();
    for t in &ir.triggers {
        let items = match ir.pin_data.get(&t.node) {
            Some(rows) if !rows.is_empty() => Value::Array(rows.clone()),
            _ => match t.kind {
                TriggerKind::Webhook => json!([{"headers": {}, "params": {}, "query": {}, "body": {}}]),
                TriggerKind::Schedule => json!([{"timestamp": "2024-01-15T12:00:00.000+00:00", "Timezone": "UTC"}]),
                TriggerKind::Chat => json!([{"sessionId": "n8n2py-test-session", "action": "sendMessage", "chatInput": "Hello"}]),
                _ => json!([{}]),
            },
        };
        triggers.insert(t.node.clone(), items);
    }
    let mut http = serde_json::Map::new();
    let mut unpinned = vec![];
    for n in ir.nodes.iter().filter(|n| n.op == "http.request") {
        if !ir.pin_data.contains_key(&n.id) {
            unpinned.push(json!(n.id));
        }
        let body = match ir.pin_data.get(&n.id) {
            Some(rows) => Value::Array(rows.iter().map(|r| r.get("json").cloned().unwrap_or_else(|| r.clone())).collect()),
            None => json!({}),
        };
        http.insert(n.id.clone(), body);
    }
    // AI nodes: no recorded model responses exist, so tests use a placeholder reply that every
    // provider adapter can read. It exercises the wiring, not the model's behaviour.
    const AI_REPLY: &str = "n8n2py placeholder model reply";
    for n in ir.nodes.iter().filter(|n| n.op.starts_with("ai.") && n.kind != NodeKind::Sub) {
        if !ir.pin_data.contains_key(&n.id) {
            unpinned.push(json!(n.id));
        }
    }
    // Service APIs: recorded data is node output, not the provider's API response, so a
    // service call cannot be replayed; tests stop there and report it as unverified.
    for n in ir.nodes.iter().filter(|n| n.op.starts_with("integration.") && SERVICE_OPS.contains(&n.op.as_str())) {
        unpinned.push(json!(n.id));
        http.insert(n.id.clone(), json!({}));
    }
    for n in ir.nodes.iter().filter(|n| n.op == "ai.model") {
        http.insert(
            n.id.clone(),
            json!({"choices": [{"index": 0, "message": {"role": "assistant", "content": AI_REPLY}, "finish_reason": "stop"}],
                   "content": [{"type": "text", "text": AI_REPLY}],
                   "candidates": [{"content": {"role": "model", "parts": [{"text": AI_REPLY}]}}]}),
        );
    }
    for n in ir.nodes.iter().filter(|n| n.op == "ai.openai") {
        http.insert(
            n.id.clone(),
            json!({"choices": [{"index": 0, "message": {"role": "assistant", "content": AI_REPLY}, "finish_reason": "stop"}]}),
        );
    }
    let env: serde_json::Map<String, Value> = env_keys.iter().map(|k| (k.clone(), json!("test-value"))).collect();
    let branch_cases = crate::validate::branches::cases(ir);
    json!({"triggers": triggers, "http": http, "http_unpinned": unpinned, "env": env, "branch_cases": branch_cases, "synthetic_triggers": synthetic})
}
