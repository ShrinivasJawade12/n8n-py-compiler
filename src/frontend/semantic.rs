//! A4: semantic analysis. Produces diagnostics; never rejects legitimate n8n loops.
use super::ast::Workflow;
use super::catalog::{self, Support};
use super::symbols::SymbolTable;
use crate::diagnostics::{Diagnostic, Severity};
use petgraph::algo::tarjan_scc;
use petgraph::graph::{DiGraph, NodeIndex};
use petgraph::visit::{Dfs, Reversed};
use std::collections::{BTreeMap, BTreeSet};

pub fn analyze(wf: &Workflow, syms: &SymbolTable, diags: &mut Vec<Diagnostic>) {
    let mut g: DiGraph<&str, ()> = DiGraph::new();
    let idx: BTreeMap<&str, NodeIndex> = wf.nodes.iter().map(|n| (n.name.as_str(), g.add_node(n.name.as_str()))).collect();

    for c in wf.connections.iter().filter(|c| c.kind == "main") {
        match (idx.get(c.source.as_str()), idx.get(c.target.as_str())) {
            (Some(a), Some(b)) => {
                g.add_edge(*a, *b, ());
            }
            (None, _) => diags.push(Diagnostic::new(Severity::Error, "E003", format!("connection from unknown node '{}'", c.source))),
            (_, None) => {
                diags.push(Diagnostic::new(Severity::Error, "E004", format!("connection to unknown node '{}'", c.target)).node(&c.source))
            }
        }
    }

    // Triggers and reachability.
    if wf.triggers.is_empty() {
        diags.push(Diagnostic::new(Severity::Warning, "W010", "workflow has no trigger node"));
    }
    let mut reachable = BTreeSet::new();
    for t in &wf.triggers {
        if let Some(&s) = idx.get(t.node.as_str()) {
            let mut dfs = Dfs::new(&g, s);
            while let Some(n) = dfs.next(&g) {
                reachable.insert(n);
            }
        }
    }
    // AI sub-nodes (models, tools, memory...) attached to reachable nodes are in use.
    loop {
        let more: Vec<NodeIndex> = wf
            .connections
            .iter()
            .filter(|c| c.kind.starts_with("ai_"))
            .filter_map(|c| Some((*idx.get(c.source.as_str())?, *idx.get(c.target.as_str())?)))
            .filter(|(s, d)| reachable.contains(d) && !reachable.contains(s))
            .map(|(s, _)| s)
            .collect();
        if more.is_empty() {
            break;
        }
        reachable.extend(more);
    }
    for n in &wf.nodes {
        if n.disabled {
            diags.push(Diagnostic::new(Severity::Info, "I018", "node is disabled (data passes through)").node(&n.name));
        }
        if !wf.triggers.is_empty() && !reachable.contains(&idx[n.name.as_str()]) {
            diags.push(Diagnostic::new(Severity::Warning, "W011", "node is not reachable from any trigger").node(&n.name));
        }
        // Node type support.
        match catalog::lookup(&n.node_type) {
            None => diags.push(
                Diagnostic::new(Severity::Warning, "W020", format!("unsupported node type '{}' v{}", n.node_type, n.type_version))
                    .node(&n.name),
            ),
            Some(spec) => {
                if n.type_version < spec.min_version || n.type_version > spec.max_version {
                    diags.push(
                        Diagnostic::new(
                            Severity::Warning,
                            "W021",
                            format!(
                                "version {} of '{}' outside supported range {}..={}",
                                n.type_version, spec.short_type, spec.min_version, spec.max_version
                            ),
                        )
                        .node(&n.name),
                    );
                }
                if spec.support == Support::Later {
                    diags.push(
                        Diagnostic::new(Severity::Info, "I022", "integration recognised; converter not in priority set").node(&n.name),
                    );
                }
            }
        }
    }

    // Expression references.
    for n in &wf.nodes {
        let Some(sym) = syms.nodes.get(&n.name) else { continue };
        let me = idx[n.name.as_str()];
        let mut ancestors = BTreeSet::new();
        let rev = Reversed(&g);
        let mut dfs = Dfs::new(rev, me);
        while let Some(a) = dfs.next(rev) {
            if a != me {
                ancestors.insert(g[a]);
            }
        }
        for e in &sym.expressions {
            for r in &e.info.node_refs {
                if !idx.contains_key(r.as_str()) {
                    diags.push(
                        Diagnostic::new(Severity::Error, "E012", format!("expression references unknown node '{r}'"))
                            .node(&n.name)
                            .param(&e.param),
                    );
                } else if !ancestors.contains(r.as_str()) {
                    diags.push(
                        Diagnostic::new(
                            Severity::Warning,
                            "W013",
                            format!("expression references '{r}', which is not upstream and may not have run"),
                        )
                        .node(&n.name)
                        .param(&e.param),
                    );
                }
            }
        }
    }

    // Cycles: legitimate through loop-capable nodes; otherwise warn.
    for scc in tarjan_scc(&g) {
        let is_cycle = scc.len() > 1 || g.contains_edge(scc[0], scc[0]);
        if !is_cycle {
            continue;
        }
        let mut names: Vec<&str> = scc.iter().map(|i| g[*i]).collect();
        names.sort_unstable();
        let looped = names.iter().any(|n| wf.node(n).and_then(|x| catalog::lookup(&x.node_type)).is_some_and(|s| s.loop_capable));
        let (sev, code, msg) = if looped {
            (Severity::Info, "I040", "loop through a loop-capable node")
        } else {
            (Severity::Warning, "W041", "cycle without a loop-capable node; runs until a branch stops producing items")
        };
        diags.push(Diagnostic::new(sev, code, format!("{msg}: {}", names.join(" → "))));
    }
}
