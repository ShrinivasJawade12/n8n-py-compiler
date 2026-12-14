//! IR v1: normalized, target-independent workflow representation.
//! Nothing here refers to Python. Expressions use the language-neutral expression tree
//! produced by the frontend (`Expr`), which code generators translate per target.
use crate::diagnostics::Severity;
use crate::frontend::ast::{ExecutionOrder, OnError, TriggerKind};
use crate::frontend::expr_parser::{Expr, ExprInfo};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrWorkflow {
    pub ir_version: String,
    pub meta: IrMeta,
    pub settings: IrSettings,
    pub nodes: Vec<IrNode>,
    pub edges: Vec<IrEdge>,
    pub triggers: Vec<IrTrigger>,
    pub credentials: Vec<IrCredential>,
    /// Environment-variable secrets extracted from literal parameters (never stored in IR).
    pub secrets: Vec<IrSecret>,
    pub pin_data: BTreeMap<String, Vec<Value>>,
    pub diagnostics: Vec<IrDiagnostic>,
    /// Expressions used in several places; backends may emit them once as helpers (IR ≥ 1.1).
    #[serde(default)]
    pub shared_exprs: Vec<IrSharedExpr>,
    /// Optimization passes that changed this IR, in order (IR ≥ 1.1).
    #[serde(default)]
    pub optimizations: Vec<String>,
    /// Minimal capability set the generated program needs (IR ≥ 1.2; filled by `prune_dependencies`).
    #[serde(default)]
    pub requirements: Vec<String>,
    /// AI sub-connections: `src` (a sub-node) configures `dst` (IR >= 1.3).
    #[serde(default)]
    pub attachments: Vec<IrAttachment>,
}

impl IrWorkflow {
    /// Sub-nodes attached to `dst` with connection `kind`, in slot order.
    pub fn attached(&self, dst: &str, kind: &str) -> Vec<&IrAttachment> {
        let mut v: Vec<&IrAttachment> = self.attachments.iter().filter(|a| a.dst == dst && a.kind == kind).collect();
        v.sort_by_key(|a| a.index);
        v
    }
}

/// An AI sub-connection (`ai_languageModel`, `ai_tool`, `ai_memory`, `ai_outputParser`, ...).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct IrAttachment {
    pub kind: String,
    pub src: String,
    pub dst: String,
    /// Input slot on `dst` (e.g. the second model of a fallback pair).
    pub index: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrSharedExpr {
    pub id: String,
    pub expr: Expr,
    /// `(node id, parameter path)` of each use.
    pub uses: Vec<(String, String)>,
}

impl IrWorkflow {
    pub fn node(&self, id: &str) -> Option<&IrNode> {
        self.nodes.iter().find(|n| n.id == id)
    }
    pub fn node_by_name(&self, name: &str) -> Option<&IrNode> {
        self.nodes.iter().find(|n| n.name == name)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrMeta {
    pub name: String,
    pub n8n_id: Option<String>,
    /// FNV-1a 64 of the source JSON text, hex.
    pub source_hash: String,
    pub compiler_version: String,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrSettings {
    pub execution_order: ExecutionOrder,
    pub timezone: Option<String>,
    pub error_workflow: Option<String>,
    pub execution_timeout_s: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Trigger,
    Action,
    Condition,
    Transform,
    Flow,
    Integration,
    /// AI sub-node (model, memory, tool, output parser, ...): never executed in the main
    /// flow; configures the node it is attached to (IR >= 1.3).
    Sub,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrSource {
    pub n8n_type: String,
    pub type_version: f64,
    pub n8n_id: String,
    pub position: (f64, f64),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrRetry {
    pub enabled: bool,
    pub max_tries: u32,
    pub wait_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct IrFlags {
    pub disabled: bool,
    pub always_output_data: bool,
    pub execute_once: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrNode {
    /// Stable identifier, unique, `[a-z0-9_]+` (safe for any target language).
    pub id: String,
    /// Original n8n node name (expressions reference nodes by name).
    pub name: String,
    pub kind: NodeKind,
    /// Operation, e.g. `trigger.manual`, `http.request`, `flow.if`, `unsupported`.
    pub op: String,
    pub source: IrSource,
    pub params: Vec<IrParam>,
    pub inputs: usize,
    /// One label per output port, in port order.
    pub outputs: Vec<String>,
    pub error_policy: OnError,
    pub retry: IrRetry,
    pub flags: IrFlags,
    /// Keys into `IrWorkflow::credentials`.
    pub credentials: Vec<String>,
    pub notes: Option<String>,
}

impl IrNode {
    pub fn param(&self, name: &str) -> Option<&IrValue> {
        self.params.iter().find(|p| p.name == name).map(|p| &p.value)
    }
    /// Visit every parameter value (recursively) with its dotted path.
    pub fn for_each_value<'a>(&'a self, f: &mut dyn FnMut(&str, &'a IrValue)) {
        fn go<'a>(path: &str, v: &'a IrValue, f: &mut dyn FnMut(&str, &'a IrValue)) {
            f(path, v);
            match v {
                IrValue::List { items } => items.iter().enumerate().for_each(|(i, x)| go(&format!("{path}[{i}]"), x, f)),
                IrValue::Map { entries } => entries.iter().for_each(|p| go(&format!("{path}.{}", p.name), &p.value, f)),
                _ => {}
            }
        }
        for p in &self.params {
            go(&p.name, &p.value, f);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrParam {
    pub name: String,
    pub value: IrValue,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum IrValue {
    Const {
        v: Value,
    },
    /// Whole value is a single expression; result keeps its type.
    Expr {
        src: String,
        expr: Expr,
        info: ExprInfo,
    },
    /// Mixed literal/expression text; result is a string.
    Template {
        src: String,
        parts: Vec<IrTplPart>,
        info: ExprInfo,
    },
    /// Reference to a secret supplied via environment variable.
    Secret {
        key: String,
    },
    /// Outside the supported subset; must be reported, never guessed.
    Opaque {
        src: String,
        reason: String,
    },
    List {
        items: Vec<IrValue>,
    },
    Map {
        entries: Vec<IrParam>,
    },
}

impl IrValue {
    pub fn as_const(&self) -> Option<&Value> {
        match self {
            IrValue::Const { v } => Some(v),
            _ => None,
        }
    }
    pub fn get(&self, key: &str) -> Option<&IrValue> {
        match self {
            IrValue::Map { entries } => entries.iter().find(|p| p.name == key).map(|p| &p.value),
            _ => None,
        }
    }
    pub fn visit<'a>(&'a self, f: &mut dyn FnMut(&'a IrValue)) {
        f(self);
        match self {
            IrValue::List { items } => items.iter().for_each(|x| x.visit(f)),
            IrValue::Map { entries } => entries.iter().for_each(|p| p.value.visit(f)),
            _ => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum IrTplPart {
    Lit { v: String },
    Expr { expr: Expr },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct IrEdge {
    pub src: String,
    pub src_output: usize,
    pub dst: String,
    pub dst_input: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrTrigger {
    pub node: String,
    pub kind: TriggerKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrCredential {
    /// Environment-variable prefix, e.g. `CRED_HTTPHEADERAUTH_ORDERS_API`.
    pub key: String,
    pub cred_type: String,
    pub name: String,
    pub used_by: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrSecret {
    pub key: String,
    pub node: String,
    pub param: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrDiagnostic {
    pub severity: Severity,
    pub code: String,
    pub message: String,
    pub node: Option<String>,
    pub param: Option<String>,
}
