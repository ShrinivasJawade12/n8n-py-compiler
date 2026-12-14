//! A5: symbol table over nodes, ports, expressions and credential references.
use super::ast::{CredentialRef, Workflow};
use super::expr_parser::ExprInfo;
use crate::diagnostics::{Diagnostic, Severity};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize)]
pub struct ExprSymbol {
    pub param: String,
    pub source: String,
    pub info: ExprInfo,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeSymbol {
    pub index: usize,
    pub id: String,
    pub node_type: String,
    pub type_version: f64,
    pub inputs_used: BTreeSet<usize>,
    pub outputs_used: BTreeSet<usize>,
    pub expressions: Vec<ExprSymbol>,
    pub credentials: Vec<CredentialRef>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SymbolTable {
    pub nodes: BTreeMap<String, NodeSymbol>,
    pub ids: BTreeMap<String, String>,
    pub env_vars: BTreeSet<String>,
    pub credential_types: BTreeSet<String>,
}

impl SymbolTable {
    pub fn build(wf: &Workflow, diags: &mut Vec<Diagnostic>) -> Self {
        let mut t = SymbolTable::default();
        for (index, n) in wf.nodes.iter().enumerate() {
            let mut expressions = Vec::new();
            for p in &n.parameters {
                p.value.for_each_expr(&p.name, &mut |path, e| {
                    t.env_vars.extend(e.info.env_vars.iter().cloned());
                    expressions.push(ExprSymbol { param: path.to_string(), source: e.source.clone(), info: e.info.clone() });
                });
            }
            for c in &n.credentials {
                t.credential_types.insert(c.cred_type.clone());
            }
            let sym = NodeSymbol {
                index,
                id: n.id.clone(),
                node_type: n.node_type.clone(),
                type_version: n.type_version,
                inputs_used: BTreeSet::new(),
                outputs_used: BTreeSet::new(),
                expressions,
                credentials: n.credentials.clone(),
            };
            if t.nodes.insert(n.name.clone(), sym).is_some() {
                diags.push(Diagnostic::new(Severity::Error, "E001", "duplicate node name").node(&n.name));
            }
            if let Some(prev) = t.ids.insert(n.id.clone(), n.name.clone()) {
                diags.push(
                    Diagnostic::new(Severity::Error, "E002", format!("duplicate node id '{}' (also used by '{prev}')", n.id)).node(&n.name),
                );
            }
        }
        for c in &wf.connections {
            if let Some(s) = t.nodes.get_mut(&c.source) {
                s.outputs_used.insert(c.source_output);
            }
            if let Some(s) = t.nodes.get_mut(&c.target) {
                s.inputs_used.insert(c.target_input);
            }
        }
        t
    }
}
