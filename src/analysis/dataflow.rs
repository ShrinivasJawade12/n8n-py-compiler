//! Data-flow analysis: what each node reads (item fields, other nodes, env) and writes.
use crate::frontend::expr_parser::ExprInfo;
use crate::ir::{IrNode, IrValue, IrWorkflow};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct NodeFlow {
    pub reads_item: bool,
    pub json_reads: BTreeSet<String>,
    /// Ids of other nodes whose output this node reads through expressions.
    pub node_refs: BTreeSet<String>,
    pub env_vars: BTreeSet<String>,
    /// Item fields this node is known to set (Set node assignments).
    pub writes: BTreeSet<String>,
    pub impure: bool,
    /// Contains opaque expressions or free-form code that may reference anything.
    pub opaque: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DataFlow {
    pub nodes: BTreeMap<String, NodeFlow>,
    pub referenced_by: BTreeMap<String, BTreeSet<String>>,
    /// Nodes that may be referenced by code the compiler cannot analyse (Code / Opaque),
    /// found by name in that code. Optimizations must treat them as referenced.
    pub maybe_referenced: BTreeSet<String>,
}

impl DataFlow {
    pub fn is_referenced(&self, id: &str) -> bool {
        self.referenced_by.get(id).is_some_and(|s| !s.is_empty()) || self.maybe_referenced.contains(id)
    }
}

pub fn value_info(v: &IrValue) -> Option<&ExprInfo> {
    match v {
        IrValue::Expr { info, .. } | IrValue::Template { info, .. } => Some(info),
        _ => None,
    }
}

/// Free-form code text in a node (Code node source, opaque expressions).
pub fn opaque_texts(n: &IrNode) -> Vec<&str> {
    let mut out = Vec::new();
    n.for_each_value(&mut |path, v| match v {
        IrValue::Opaque { src, .. } => out.push(src.as_str()),
        IrValue::Const { v: serde_json::Value::String(s) }
            if n.op == "data.code" && (path == "jsCode" || path == "pythonCode" || path == "functionCode") =>
        {
            out.push(s.as_str())
        }
        _ => {}
    });
    out
}

pub fn set_writes(n: &IrNode) -> BTreeSet<String> {
    let mut w = BTreeSet::new();
    if n.op != "data.set" {
        return w;
    }
    n.for_each_value(&mut |path, v| {
        let is_name = path.ends_with(".name") && (path.starts_with("assignments.assignments[") || path.starts_with("values."));
        if let (true, IrValue::Const { v: serde_json::Value::String(s) }) = (is_name, v) {
            w.insert(s.clone());
        }
    });
    w
}

pub fn analyze(ir: &IrWorkflow) -> DataFlow {
    let id_by_name: BTreeMap<&str, &str> = ir.nodes.iter().map(|n| (n.name.as_str(), n.id.as_str())).collect();
    let mut df = DataFlow::default();
    for n in &ir.nodes {
        let mut f = NodeFlow { writes: set_writes(n), ..Default::default() };
        n.for_each_value(&mut |_, v| {
            if let Some(i) = value_info(v) {
                f.reads_item |= i.uses_item;
                f.impure |= i.impure;
                f.json_reads.extend(i.json_paths.iter().cloned());
                f.env_vars.extend(i.env_vars.iter().cloned());
                for r in &i.node_refs {
                    if let Some(id) = id_by_name.get(r.as_str()) {
                        f.node_refs.insert((*id).to_string());
                    }
                }
            }
        });
        let texts = opaque_texts(n);
        if !texts.is_empty() {
            f.opaque = true;
            for other in &ir.nodes {
                if texts.iter().any(|t| t.contains(&other.name)) {
                    df.maybe_referenced.insert(other.id.clone());
                }
            }
        }
        for r in &f.node_refs {
            df.referenced_by.entry(r.clone()).or_default().insert(n.id.clone());
        }
        df.nodes.insert(n.id.clone(), f);
    }
    df
}
