//! IR validation rules. Run after building, after deserializing, and after every optimization pass.
use super::builder::KNOWN_OPS;
use super::schema::*;
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub rule: &'static str,
    pub message: String,
}

fn v(rule: &'static str, message: String) -> Violation {
    Violation { rule, message }
}

pub fn validate(ir: &IrWorkflow) -> Vec<Violation> {
    let mut out = Vec::new();
    let major = |s: &str| s.split('.').next().unwrap_or("").to_string();
    if major(&ir.ir_version) != major(crate::IR_VERSION) {
        out.push(v("V001", format!("IR version {} incompatible with {}", ir.ir_version, crate::IR_VERSION)));
    }
    let mut ids = BTreeSet::new();
    let mut names = BTreeSet::new();
    for n in &ir.nodes {
        if !ids.insert(n.id.as_str()) {
            out.push(v("V002", format!("duplicate node id '{}'", n.id)));
        }
        if !names.insert(n.name.as_str()) {
            out.push(v("V003", format!("duplicate node name '{}'", n.name)));
        }
        if n.id.is_empty()
            || !n.id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            || n.id.starts_with(|c: char| c.is_ascii_digit())
        {
            out.push(v("V004", format!("node id '{}' is not a safe identifier", n.id)));
        }
        if !KNOWN_OPS.contains(&n.op.as_str()) {
            out.push(v("V005", format!("node '{}' has unknown op '{}'", n.id, n.op)));
        }
        if (n.op == "unsupported") != (n.kind == NodeKind::Unsupported) {
            out.push(v("V006", format!("node '{}' kind/op mismatch", n.id)));
        }
        if n.kind == NodeKind::Trigger && n.inputs != 0 {
            out.push(v("V007", format!("trigger '{}' must have no inputs", n.id)));
        }
        if n.outputs.is_empty() {
            out.push(v("V008", format!("node '{}' has no outputs", n.id)));
        }
        for c in &n.credentials {
            if !ir.credentials.iter().any(|x| &x.key == c) {
                out.push(v("V009", format!("node '{}' references unknown credential '{c}'", n.id)));
            }
        }
        for p in &n.params {
            p.value.visit(&mut |val| {
                if let IrValue::Secret { key } = val {
                    if !ir.secrets.iter().any(|s| &s.key == key) {
                        out.push(v("V010", format!("node '{}' references undeclared secret '{key}'", n.id)));
                    }
                }
                if let IrValue::Const { v: serde_json::Value::String(s) } = val {
                    if super::builder::contains_secret_text(s) {
                        out.push(v("V011", format!("node '{}' param '{}' contains a literal secret", n.id, p.name)));
                    }
                }
            });
        }
    }
    for e in &ir.edges {
        match (ir.node(&e.src), ir.node(&e.dst)) {
            (Some(s), Some(d)) => {
                if e.src_output >= s.outputs.len() {
                    out.push(v("V020", format!("edge {}[{}] → {}: source has {} outputs", e.src, e.src_output, e.dst, s.outputs.len())));
                }
                if e.dst_input >= d.inputs {
                    out.push(v("V021", format!("edge {} → {}[{}]: target has {} inputs", e.src, e.dst, e.dst_input, d.inputs)));
                }
            }
            _ => out.push(v("V022", format!("edge {} → {} references a missing node", e.src, e.dst))),
        }
    }
    for a in &ir.attachments {
        match (ir.node(&a.src), ir.node(&a.dst)) {
            (Some(s), Some(_)) if s.kind == NodeKind::Sub || s.kind == NodeKind::Unsupported => {}
            (Some(_), Some(_)) => out.push(v("V042", format!("attachment source '{}' is not an AI sub-node", a.src))),
            _ => out.push(v("V043", format!("attachment {} -> {} references a missing node", a.src, a.dst))),
        }
    }
    for t in &ir.triggers {
        match ir.node(&t.node) {
            Some(n) if n.kind == NodeKind::Trigger || n.kind == NodeKind::Unsupported => {}
            Some(_) => out.push(v("V030", format!("trigger '{}' is not a trigger node", t.node))),
            None => out.push(v("V031", format!("trigger '{}' references a missing node", t.node))),
        }
    }
    for k in ir.pin_data.keys() {
        if ir.node(k).is_none() {
            out.push(v("V040", format!("pin data for missing node '{k}'")));
        }
    }
    out
}
