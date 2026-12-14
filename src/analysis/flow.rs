//! Control-structure analysis: conditional branches (with statically decided outputs),
//! unreachable execution paths, merge operations and loop structure.
use super::cfg::Cfg;
use super::conditions::const_condition;
use crate::diagnostics::Severity;
use crate::ir::{IrDiagnostic, IrNode, IrValue, IrWorkflow};
use petgraph::visit::EdgeRef;
use petgraph::Direction;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputStatus {
    /// Receives items whenever the node receives items and the condition is constant-true.
    Always,
    /// Can never receive items (constant condition).
    Never,
    /// Depends on runtime data.
    Dynamic,
    /// Nothing is connected to this output.
    Unconnected,
}

#[derive(Debug, Clone, Serialize)]
pub struct OutputInfo {
    pub port: usize,
    pub label: String,
    pub targets: Vec<String>,
    pub status: OutputStatus,
}

#[derive(Debug, Clone, Serialize)]
pub struct BranchInfo {
    pub node: String,
    pub op: String,
    pub outputs: Vec<OutputInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MergeInfo {
    pub node: String,
    pub mode: String,
    pub declared_inputs: usize,
    pub connected_inputs: Vec<usize>,
    pub match_fields: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoopStructure {
    pub node: String,
    pub batch_size: Option<i64>,
    pub loop_returns: bool,
    pub done_connected: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct FlowReport {
    pub branches: Vec<BranchInfo>,
    /// Nodes reachable in the graph but only through outputs that can never fire.
    pub statically_unreachable: Vec<String>,
    pub merges: Vec<MergeInfo>,
    pub loops: Vec<LoopStructure>,
    pub diagnostics: Vec<IrDiagnostic>,
}

fn d(sev: Severity, code: &str, node: &str, msg: String) -> IrDiagnostic {
    IrDiagnostic { severity: sev, code: code.into(), message: msg, node: Some(node.into()), param: None }
}

fn str_param<'a>(n: &'a IrNode, path: &[&str]) -> Option<&'a str> {
    let mut v = n.param(path[0])?;
    for k in &path[1..] {
        v = v.get(k)?;
    }
    v.as_const()?.as_str()
}

fn output_status(n: &IrNode, port: usize, connected: bool) -> OutputStatus {
    if !connected {
        return OutputStatus::Unconnected;
    }
    if n.flags.disabled {
        return if port == 0 { OutputStatus::Always } else { OutputStatus::Never };
    }
    match (n.op.as_str(), const_condition(n)) {
        ("flow.if", Some(r)) => match (port, r) {
            (0, true) | (1, false) => OutputStatus::Always,
            (0 | 1, _) => OutputStatus::Never,
            _ => OutputStatus::Dynamic, // error output
        },
        ("flow.filter", Some(r)) if port == 0 => {
            if r {
                OutputStatus::Always
            } else {
                OutputStatus::Never
            }
        }
        ("flow.filter", Some(r)) if port == 1 => {
            if r {
                OutputStatus::Never
            } else {
                OutputStatus::Always
            }
        }
        _ => OutputStatus::Dynamic,
    }
}

pub fn analyze(ir: &IrWorkflow, cfg: &Cfg) -> FlowReport {
    let mut r = FlowReport::default();
    let mut never: BTreeSet<(String, usize)> = BTreeSet::new();

    for n in &ir.nodes {
        let Some(&ix) = cfg.idx.get(&n.id) else { continue };
        let mut by_port: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for e in cfg.g.edges_directed(ix, Direction::Outgoing) {
            by_port.entry(e.weight().out).or_default().push(cfg.g[e.target()].clone());
        }
        let is_branch = matches!(n.op.as_str(), "flow.if" | "flow.switch" | "flow.filter") || n.outputs.len() > 1 || n.flags.disabled;
        if !is_branch {
            continue;
        }
        let mut outputs = Vec::new();
        for (port, label) in n.outputs.iter().enumerate() {
            let mut targets = by_port.remove(&port).unwrap_or_default();
            targets.sort();
            targets.dedup();
            let status = output_status(n, port, !targets.is_empty());
            if status == OutputStatus::Never {
                never.insert((n.id.clone(), port));
                r.diagnostics.push(d(
                    Severity::Warning,
                    "F001",
                    &n.id,
                    format!("output '{label}' can never receive items (constant condition)"),
                ));
            }
            outputs.push(OutputInfo { port, label: label.clone(), targets, status });
        }
        if n.op != "flow.loop" && !n.flags.disabled {
            r.branches.push(BranchInfo { node: n.id.clone(), op: n.op.clone(), outputs });
        }
    }

    // Reachability ignoring outputs that can never fire.
    let full = cfg.reachable(ir);
    let mut live = BTreeSet::new();
    let mut q: VecDeque<_> = ir.triggers.iter().filter_map(|t| cfg.idx.get(&t.node).copied()).collect();
    while let Some(ix) = q.pop_front() {
        if !live.insert(ix) {
            continue;
        }
        let id = &cfg.g[ix];
        for e in cfg.g.edges_directed(ix, Direction::Outgoing) {
            if !never.contains(&(id.clone(), e.weight().out)) {
                q.push_back(e.target());
            }
        }
    }
    let live: BTreeSet<String> = live.into_iter().map(|i| cfg.g[i].clone()).collect();
    r.statically_unreachable = full.difference(&live).cloned().collect();
    for u in &r.statically_unreachable {
        r.diagnostics.push(d(Severity::Warning, "F002", u, "node is only reachable through outputs that never fire".into()));
    }

    // Merge operations.
    for n in ir.nodes.iter().filter(|n| n.op == "flow.merge") {
        let mode = str_param(n, &["mode"]).unwrap_or("append").to_string();
        let combine_by = str_param(n, &["combineBy"]).or(str_param(n, &["joinMode"]));
        let mut connected: Vec<usize> = ir.edges.iter().filter(|e| e.dst == n.id).map(|e| e.dst_input).collect();
        connected.sort();
        connected.dedup();
        let mut match_fields = Vec::new();
        if let Some(s) = str_param(n, &["fieldsToMatchString"]) {
            match_fields.extend(s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()));
        }
        if let Some(IrValue::List { items }) = n.param("fieldsToMatch").and_then(|f| f.get("values")) {
            for it in items {
                for k in ["field1", "field2"] {
                    if let Some(f) = it.get(k).and_then(|v| v.as_const()).and_then(|v| v.as_str()) {
                        match_fields.push(f.to_string());
                    }
                }
            }
        }
        for i in 0..n.inputs {
            if !connected.contains(&i) {
                r.diagnostics.push(d(
                    Severity::Warning,
                    "M001",
                    &n.id,
                    format!("merge input {} is not connected; in '{mode}' mode the node may wait or emit only the other input", i + 1),
                ));
            }
        }
        let mode = match combine_by {
            Some(c) => format!("{mode}:{c}"),
            None => mode,
        };
        r.merges.push(MergeInfo { node: n.id.clone(), mode, declared_inputs: n.inputs, connected_inputs: connected, match_fields });
    }

    // Loop structure (Loop Over Items v3: output 0 = done, 1 = loop).
    for n in ir.nodes.iter().filter(|n| n.op == "flow.loop") {
        let batch_size = n.param("batchSize").and_then(|v| v.as_const()).and_then(|v| v.as_i64());
        let loop_port = if n.outputs.len() >= 2 { 1 } else { 0 };
        let me = cfg.idx[&n.id];
        let starts: Vec<_> =
            cfg.g.edges_directed(me, Direction::Outgoing).filter(|e| e.weight().out == loop_port).map(|e| e.target()).collect();
        let mut seen = BTreeSet::new();
        let mut q: VecDeque<_> = starts.into_iter().collect();
        let mut returns = false;
        while let Some(x) = q.pop_front() {
            if x == me {
                returns = true;
                break;
            }
            if seen.insert(x) {
                q.extend(cfg.g.neighbors_directed(x, Direction::Outgoing));
            }
        }
        let done_connected = n.outputs.len() >= 2 && ir.edges.iter().any(|e| e.src == n.id && e.src_output == 0);
        if !returns {
            r.diagnostics.push(d(
                Severity::Warning,
                "L001",
                &n.id,
                "loop output never leads back to the loop node; only the first batch is processed".into(),
            ));
        }
        if batch_size.is_some_and(|b| b < 1) {
            r.diagnostics.push(d(Severity::Error, "L002", &n.id, "batch size must be at least 1".into()));
        }
        r.loops.push(LoopStructure { node: n.id.clone(), batch_size, loop_returns: returns, done_connected });
    }
    r
}
