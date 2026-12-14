//! Graph-rewriting helpers shared by optimization passes.
use crate::analysis::dataflow::DataFlow;
use crate::ir::{IrEdge, IrWorkflow, NodeKind};

/// Conditions under which removing a node cannot change observable behaviour beyond what
/// the specific pass reasons about: not referenced (even possibly), not pinned, no special
/// flags, not a trigger, has downstream nodes on every rewired path.
pub fn removable(ir: &IrWorkflow, df: &DataFlow, id: &str) -> bool {
    let Some(n) = ir.node(id) else { return false };
    n.kind != NodeKind::Trigger
        && !ir.triggers.iter().any(|t| t.node == id)
        && !df.is_referenced(id)
        && !ir.pin_data.contains_key(id)
        && !n.flags.always_output_data
        && !n.flags.execute_once
        && n.inputs == 1
}

/// Replace `node` by wiring its predecessors directly to the targets of `node`'s output
/// `port`. Edges from other outputs are dropped. Refuses (returns false) when:
/// - a predecessor output also feeds other nodes (would change n8n v1 sibling ordering),
/// - the chosen output has no targets (would change which node runs last),
/// - the rewiring would create a duplicate edge (would change how often a node runs).
pub fn bypass(ir: &mut IrWorkflow, node: &str, port: usize) -> bool {
    let ins: Vec<IrEdge> = ir.edges.iter().filter(|e| e.dst == node).cloned().collect();
    let outs: Vec<IrEdge> = ir.edges.iter().filter(|e| e.src == node && e.src_output == port).cloned().collect();
    if outs.is_empty() || ins.iter().any(|e| e.src == node) {
        return false;
    }
    for i in &ins {
        let fan = ir.edges.iter().filter(|e| e.src == i.src && e.src_output == i.src_output).count();
        if fan != 1 {
            return false;
        }
    }
    let mut new_edges: Vec<IrEdge> = ir.edges.iter().filter(|e| e.src != node && e.dst != node).cloned().collect();
    for i in &ins {
        for o in &outs {
            let e = IrEdge { src: i.src.clone(), src_output: i.src_output, dst: o.dst.clone(), dst_input: o.dst_input };
            if new_edges.contains(&e) {
                return false;
            }
            new_edges.push(e);
        }
    }
    new_edges.sort();
    ir.edges = new_edges;
    remove_node(ir, node);
    true
}

pub fn remove_node(ir: &mut IrWorkflow, id: &str) {
    ir.nodes.retain(|n| n.id != id);
    ir.edges.retain(|e| e.src != id && e.dst != id);
    ir.pin_data.remove(id);
    for c in &mut ir.credentials {
        c.used_by.retain(|u| u != id);
    }
    ir.credentials.retain(|c| !c.used_by.is_empty());
    ir.secrets.retain(|s| s.node != id);
}
