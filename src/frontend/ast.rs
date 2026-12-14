//! A3: normalized workflow syntax tree produced by the parser.
use super::expr_parser::{Expr, ExprInfo};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize)]
pub struct Workflow {
    pub id: Option<String>,
    pub name: String,
    pub nodes: Vec<WorkflowNode>,
    pub connections: Vec<WorkflowConnection>,
    pub settings: WorkflowSettings,
    pub triggers: Vec<WorkflowTrigger>,
    /// Sample data pinned in the editor, keyed by node name (used for equivalence tests).
    pub pin_data: BTreeMap<String, Vec<Value>>,
    pub active: bool,
}

impl Workflow {
    pub fn node(&self, name: &str) -> Option<&WorkflowNode> {
        self.nodes.iter().find(|n| n.name == name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnError {
    StopWorkflow,
    ContinueRegularOutput,
    ContinueErrorOutput,
}

#[derive(Debug, Clone, Serialize)]
pub struct RetryPolicy {
    pub enabled: bool,
    pub max_tries: u32,
    pub wait_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CredentialRef {
    pub cred_type: String,
    pub id: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkflowNode {
    pub id: String,
    pub name: String,
    pub node_type: String,
    pub type_version: f64,
    pub position: (f64, f64),
    pub parameters: Vec<WorkflowParameter>,
    pub credentials: Vec<CredentialRef>,
    pub disabled: bool,
    pub on_error: OnError,
    pub retry: RetryPolicy,
    pub always_output_data: bool,
    pub execute_once: bool,
    pub notes: Option<String>,
    pub webhook_id: Option<String>,
}

impl WorkflowNode {
    pub fn param(&self, name: &str) -> Option<&ParamValue> {
        self.parameters.iter().find(|p| p.name == name).map(|p| &p.value)
    }
    /// Short type without package prefix, e.g. `httpRequest`.
    pub fn short_type(&self) -> &str {
        self.node_type.rsplit('.').next().unwrap_or(&self.node_type)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkflowParameter {
    pub name: String,
    pub value: ParamValue,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "k", content = "v", rename_all = "snake_case")]
pub enum ParamValue {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Expr(Box<WorkflowExpression>),
    List(Vec<ParamValue>),
    Map(Vec<(String, ParamValue)>),
}

impl ParamValue {
    /// Visit every expression with its dotted parameter path.
    pub fn for_each_expr<'a>(&'a self, path: &str, f: &mut dyn FnMut(&str, &'a WorkflowExpression)) {
        match self {
            ParamValue::Expr(e) => f(path, e),
            ParamValue::List(xs) => {
                for (i, x) in xs.iter().enumerate() {
                    x.for_each_expr(&format!("{path}[{i}]"), f);
                }
            }
            ParamValue::Map(kv) => {
                for (k, v) in kv {
                    v.for_each_expr(&format!("{path}.{k}"), f);
                }
            }
            _ => {}
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            ParamValue::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn get(&self, key: &str) -> Option<&ParamValue> {
        match self {
            ParamValue::Map(kv) => kv.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkflowExpression {
    /// Original parameter text including the leading `=`.
    pub source: String,
    pub parts: Vec<ExprPart>,
    /// True when the whole value is a single `{{ }}` — the result keeps its JS type
    /// instead of being stringified.
    pub single: bool,
    pub info: ExprInfo,
    /// Lex/parse error, if any. The affected part is stored as `Expr::Opaque`.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum ExprPart {
    Lit { v: String },
    Code { src: String, ast: Expr },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkflowConnection {
    pub source: String,
    pub source_output: usize,
    pub target: String,
    pub target_input: usize,
    /// `main` for data; AI/tool sub-connections use other kinds (`ai_tool`, ...).
    pub kind: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKind {
    Manual,
    Webhook,
    Schedule,
    Form,
    ErrorTrigger,
    ExecuteWorkflow,
    /// AI chat trigger (`@n8n/n8n-nodes-langchain.chatTrigger`).
    Chat,
    Other,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkflowTrigger {
    pub node: String,
    pub kind: TriggerKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionOrder {
    /// n8n ≥ 1.0 default: each branch runs to completion in output order.
    V1,
    /// Legacy breadth-first-ish ordering (`v0`, or absent setting).
    Legacy,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkflowSettings {
    pub execution_order: ExecutionOrder,
    pub timezone: Option<String>,
    pub error_workflow: Option<String>,
    pub execution_timeout_s: Option<i64>,
    /// Remaining settings, preserved verbatim.
    pub extra: BTreeMap<String, Value>,
}
