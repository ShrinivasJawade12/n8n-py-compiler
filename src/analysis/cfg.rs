//! Control-flow graph over IR nodes: reachability, loops, branch and merge points,
//! execution paths and a static execution schedule.
use crate::ir::{IrWorkflow, NodeKind};
use petgraph::algo::tarjan_scc;
use petgraph::stable_graph::{NodeIndex, StableDiGraph};
use petgraph::visit::{Dfs, EdgeRef};
use petgraph::Direction;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Port {
    pub out: usize,
    pub inp: usize,
}

pub struct Cfg {
    pub g: StableDiGraph<String, Port>,
    pub idx: BTreeMap<String, NodeIndex>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LoopInfo {
    pub nodes: Vec<String>,
    /// Loop-capable nodes (`flow.loop`) that drive the cycle; empty ⇒ unbounded cycle.
    pub headers: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CfgReport {
    pub reachable: Vec<String>,
    pub unreachable: Vec<String>,
    pub loops: Vec<LoopInfo>,
    pub branch_points: Vec<String>,
    pub merge_points: Vec<String>,
    /// Static approximation of the execution order (the runtime engine decides dynamically).
    pub schedule: Vec<String>,
    pub paths: Vec<Vec<String>>,
    pub paths_truncated: bool,
}

const MAX_PATHS: usize = 256;

impl Cfg {
    pub fn build(ir: &IrWorkflow) -> Self {
        let mut g = StableDiGraph::new();
        let idx: BTreeMap<String, NodeIndex> = ir.nodes.iter().map(|n| (n.id.clone(), g.add_node(n.id.clone()))).collect();
        for e in &ir.edges {
            if let (Some(a), Some(b)) = (idx.get(&e.src), idx.get(&e.dst)) {
                g.add_edge(*a, *b, Port { out: e.src_output, inp: e.dst_input });
            }
        }
        Cfg { g, idx }
    }

    pub fn reachable(&self, ir: &IrWorkflow) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for t in &ir.triggers {
            if let Some(&s) = self.idx.get(&t.node) {
                let mut dfs = Dfs::new(&self.g, s);
                while let Some(n) = dfs.next(&self.g) {
                    out.insert(self.g[n].clone());
                }
            }
        }
        // Sub-nodes attached to reachable nodes (transitively: a tool's own model) are used.
        loop {
            let more: Vec<String> =
                ir.attachments.iter().filter(|a| out.contains(&a.dst) && !out.contains(&a.src)).map(|a| a.src.clone()).collect();
            if more.is_empty() {
                break;
            }
            out.extend(more);
        }
        out
    }

    pub fn loops(&self, ir: &IrWorkflow) -> Vec<LoopInfo> {
        let mut out = Vec::new();
        for scc in tarjan_scc(&self.g) {
            if scc.len() == 1 && self.g.find_edge(scc[0], scc[0]).is_none() {
                continue;
            }
            let mut nodes: Vec<String> = scc.iter().map(|i| self.g[*i].clone()).collect();
            nodes.sort();
            let headers = nodes.iter().filter(|n| ir.node(n).is_some_and(|x| x.op == "flow.loop")).cloned().collect();
            out.push(LoopInfo { nodes, headers });
        }
        out.sort_by(|a, b| a.nodes.cmp(&b.nodes));
        out
    }

    pub fn branch_points(&self) -> Vec<String> {
        self.collect(|n| {
            let ports: BTreeSet<usize> = self.g.edges_directed(n, Direction::Outgoing).map(|e| e.weight().out).collect();
            ports.len() > 1
        })
    }

    pub fn merge_points(&self) -> Vec<String> {
        self.collect(|n| {
            let ports: BTreeSet<usize> = self.g.edges_directed(n, Direction::Incoming).map(|e| e.weight().inp).collect();
            let preds: BTreeSet<NodeIndex> = self.g.neighbors_directed(n, Direction::Incoming).collect();
            ports.len() > 1 || preds.len() > 1
        })
    }

    fn collect(&self, f: impl Fn(NodeIndex) -> bool) -> Vec<String> {
        let mut v: Vec<String> = self.g.node_indices().filter(|n| f(*n)).map(|n| self.g[n].clone()).collect();
        v.sort();
        v
    }

    /// Children of `n` ordered as n8n v1 runs them: by output port, then canvas position (y, x).
    fn ordered_children(&self, ir: &IrWorkflow, n: NodeIndex) -> Vec<NodeIndex> {
        let mut c: Vec<(usize, f64, f64, NodeIndex)> = self
            .g
            .edges_directed(n, Direction::Outgoing)
            .map(|e| {
                let p = ir.node(&self.g[e.target()]).map_or((0.0, 0.0), |x| x.source.position);
                (e.weight().out, p.1, p.0, e.target())
            })
            .collect();
        c.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.total_cmp(&b.2)));
        let mut seen = BTreeSet::new();
        c.into_iter().map(|x| x.3).filter(|x| seen.insert(*x)).collect()
    }

    fn roots(&self, ir: &IrWorkflow) -> Vec<NodeIndex> {
        let mut t: Vec<_> = ir.triggers.iter().filter_map(|t| ir.node(&t.node)).collect();
        t.sort_by(|a, b| a.source.position.1.total_cmp(&b.source.position.1).then(a.source.position.0.total_cmp(&b.source.position.0)));
        t.iter().filter_map(|n| self.idx.get(&n.id).copied()).collect()
    }

    /// v1: depth-first per branch; legacy: breadth-first.
    pub fn schedule(&self, ir: &IrWorkflow) -> Vec<String> {
        let v1 = ir.settings.execution_order == crate::frontend::ast::ExecutionOrder::V1;
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for r in self.roots(ir) {
            let mut work: VecDeque<NodeIndex> = VecDeque::from([r]);
            while let Some(n) = if v1 { work.pop_back() } else { work.pop_front() } {
                if !seen.insert(n) {
                    continue;
                }
                out.push(self.g[n].clone());
                let mut kids = self.ordered_children(ir, n);
                if v1 {
                    kids.reverse();
                }
                work.extend(kids);
            }
        }
        out
    }

    /// Simple paths from each trigger to a sink (or back to a visited node), capped.
    pub fn paths(&self, ir: &IrWorkflow) -> (Vec<Vec<String>>, bool) {
        let mut out = Vec::new();
        let mut truncated = false;
        for r in self.roots(ir) {
            let mut stack = vec![(r, vec![r])];
            while let Some((n, path)) = stack.pop() {
                let kids: Vec<_> = self.ordered_children(ir, n).into_iter().filter(|k| !path.contains(k)).collect();
                if kids.is_empty() {
                    if out.len() >= MAX_PATHS {
                        truncated = true;
                        break;
                    }
                    out.push(path.iter().map(|i| self.g[*i].clone()).collect());
                    continue;
                }
                for k in kids.into_iter().rev() {
                    let mut p = path.clone();
                    p.push(k);
                    stack.push((k, p));
                }
            }
        }
        (out, truncated)
    }

    pub fn report(&self, ir: &IrWorkflow) -> CfgReport {
        let reachable = self.reachable(ir);
        let unreachable = ir
            .nodes
            .iter()
            .filter(|n| !reachable.contains(&n.id) && n.kind != NodeKind::Trigger && !ir.triggers.is_empty())
            .map(|n| n.id.clone())
            .collect();
        let (paths, paths_truncated) = self.paths(ir);
        CfgReport {
            reachable: reachable.into_iter().collect(),
            unreachable,
            loops: self.loops(ir),
            branch_points: self.branch_points(),
            merge_points: self.merge_points(),
            schedule: self.schedule(ir),
            paths,
            paths_truncated,
        }
    }
}
