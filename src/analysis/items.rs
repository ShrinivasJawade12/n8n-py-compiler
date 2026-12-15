//! Item-based processing model and expression resolution.
//!
//! n8n runs most nodes once per input item and links every output item to the input item
//! it came from ("paired item"). `$('X').item` follows that link back to node X. This pass
//! classifies how each node maps items and checks that every `.item` lookup has an intact
//! lineage, which the generated runtime must reproduce.
use crate::diagnostics::Severity;
use crate::frontend::expr_parser::{Expr, TplPart};
use crate::ir::{IrDiagnostic, IrNode, IrTplPart, IrValue, IrWorkflow};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemMode {
    /// Produces the first items of an execution.
    Source,
    /// One output item per input item (lineage kept).
    OneToOne,
    /// Routes or drops items without changing them (IF, Switch, Filter).
    Route,
    /// Several output items per input item (Split Out, HTTP array responses).
    Expand,
    /// Emits items in batches across iterations.
    Batch,
    /// Combines items from several inputs.
    Combine,
    /// Runs once over all items; lineage only if the code sets it.
    AllItems,
    /// Runs once regardless of item count (`executeOnce`).
    Once,
    /// Not analysable (unsupported node).
    Unknown,
}

impl ItemMode {
    /// Whether `$('X').item` lookups can follow lineage through this node.
    pub fn keeps_lineage(self) -> bool {
        matches!(self, ItemMode::OneToOne | ItemMode::Route | ItemMode::Expand | ItemMode::Batch | ItemMode::Combine | ItemMode::Source)
    }
}

pub fn item_mode(n: &IrNode) -> ItemMode {
    if n.flags.disabled {
        return ItemMode::Route;
    }
    if n.flags.execute_once {
        return ItemMode::Once;
    }
    match n.op.as_str() {
        o if o.starts_with("trigger.") => ItemMode::Source,
        "data.set" | "flow.wait" | "flow.noop" => ItemMode::OneToOne,
        "flow.if" | "flow.switch" | "flow.filter" => ItemMode::Route,
        "data.split_out" | "http.request" => ItemMode::Expand,
        // Subsets / reorderings of the input items, each keeping its own pairing.
        "data.limit" | "data.sort" | "data.remove_duplicates" => ItemMode::Route,
        "data.aggregate" | "data.summarize" => ItemMode::AllItems,
        // One input item gives any number of rows, or one file holds every item.
        "file.extract" => ItemMode::Expand,
        "file.convert" => {
            let op = n.param("operation").and_then(|v| v.as_const()).and_then(|v| v.as_str()).unwrap_or("csv");
            let each = n.param("mode").and_then(|v| v.as_const()).and_then(|v| v.as_str()) == Some("each");
            if matches!(op, "toBinary" | "toText") || (op == "toJson" && each) {
                ItemMode::OneToOne
            } else {
                ItemMode::AllItems
            }
        }
        "data.html" => match n.param("operation").and_then(|v| v.as_const()).and_then(|v| v.as_str()).unwrap_or("generateHtmlTemplate") {
            "convertToHtmlTable" => ItemMode::AllItems,
            "extractHtmlContent" => ItemMode::Expand,
            _ => ItemMode::OneToOne,
        },
        "flow.loop" => ItemMode::Batch,
        "flow.merge" => ItemMode::Combine,
        "data.code" => {
            let each = n.param("mode").and_then(|v| v.as_const()).and_then(|v| v.as_str()) == Some("runOnceForEachItem");
            if each {
                ItemMode::OneToOne
            } else {
                ItemMode::AllItems
            }
        }
        "unsupported" => ItemMode::Unknown,
        _ => ItemMode::OneToOne,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Accessor {
    /// `.item` / `$node["X"].json` — paired-item lookup.
    Item,
    /// `.first()`, `.last()`, `.all()`, `.itemMatching()`, `$items()` — positional/whole output.
    Positional,
    /// `$('X').params`, `.isExecuted`, … — no item data.
    Meta,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct ResolvedRef {
    pub node: String,
    pub target: String,
    pub accessor: Accessor,
    pub param: String,
}

fn str_arg(args: &[Expr]) -> Option<&str> {
    match args.first()? {
        Expr::Str { v } => Some(v),
        _ => None,
    }
}

/// Collect `(target node name, accessor)` for every cross-node reference in `e`.
pub fn node_accesses(e: &Expr, out: &mut Vec<(String, Accessor)>) {
    let mut handled = false;
    match e {
        // $('X').item / $('X').first() / ...
        Expr::Member { obj, prop, .. } => {
            if let Expr::Call { callee, args, .. } = obj.as_ref() {
                if matches!(callee.as_ref(), Expr::Ident { name } if name == "$") {
                    if let Some(t) = str_arg(args) {
                        let acc = match prop.as_str() {
                            "item" => Accessor::Item,
                            "first" | "last" | "all" | "itemMatching" => Accessor::Positional,
                            _ => Accessor::Meta,
                        };
                        out.push((t.to_string(), acc));
                        handled = true;
                    }
                }
            }
            // $node["X"].json → paired item (legacy syntax)
            if let Expr::Index { obj: base, index, .. } = obj.as_ref() {
                if matches!(base.as_ref(), Expr::Ident { name } if name == "$node") {
                    if let Expr::Str { v } = index.as_ref() {
                        out.push((v.clone(), if prop == "json" || prop == "binary" { Accessor::Item } else { Accessor::Meta }));
                        handled = true;
                    }
                }
            }
            if let Expr::Member { obj: base, prop: name, .. } = obj.as_ref() {
                if matches!(base.as_ref(), Expr::Ident { name } if name == "$node") {
                    out.push((name.clone(), if prop == "json" { Accessor::Item } else { Accessor::Meta }));
                    handled = true;
                }
            }
        }
        Expr::Call { callee, args, .. } if matches!(callee.as_ref(), Expr::Ident { name } if name == "$items") => {
            if let Some(t) = str_arg(args) {
                out.push((t.to_string(), Accessor::Positional));
            }
        }
        _ => {}
    }
    let _ = handled;
    walk_children(e, &mut |c| node_accesses(c, out));
}

fn walk_children(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    match e {
        Expr::Member { obj, .. } => f(obj),
        Expr::Index { obj, index, .. } => {
            f(obj);
            f(index)
        }
        Expr::Call { callee, args, .. } | Expr::New { callee, args } => {
            // Do not descend into `$('X')` itself; its argument is a name, not a reference.
            if !matches!(callee.as_ref(), Expr::Ident { name } if name == "$") {
                f(callee);
            }
            args.iter().for_each(&mut *f)
        }
        Expr::Template { parts } => parts.iter().for_each(|p| {
            if let TplPart::Expr { e } = p {
                f(e)
            }
        }),
        Expr::Array { items } => items.iter().for_each(&mut *f),
        Expr::Object { props } => props.iter().for_each(|(_, v)| f(v)),
        Expr::Spread { expr } | Expr::Unary { expr, .. } => f(expr),
        Expr::Binary { l, r, .. } => {
            f(l);
            f(r)
        }
        Expr::Cond { test, cons, alt } => {
            f(test);
            f(cons);
            f(alt)
        }
        Expr::Arrow { body, .. } => f(body),
        _ => {}
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ItemReport {
    pub modes: BTreeMap<String, ItemMode>,
    pub refs: Vec<ResolvedRef>,
    pub diagnostics: Vec<IrDiagnostic>,
}

pub fn analyze(ir: &IrWorkflow) -> ItemReport {
    let mut r = ItemReport::default();
    let id_by_name: BTreeMap<&str, &str> = ir.nodes.iter().map(|n| (n.name.as_str(), n.id.as_str())).collect();
    for n in &ir.nodes {
        r.modes.insert(n.id.clone(), item_mode(n));
    }
    for n in &ir.nodes {
        let mut found: Vec<(String, String, Accessor)> = Vec::new();
        n.for_each_value(&mut |path, v| {
            let mut acc = Vec::new();
            match v {
                IrValue::Expr { expr, .. } => node_accesses(expr, &mut acc),
                IrValue::Template { parts, .. } => parts.iter().for_each(|p| {
                    if let IrTplPart::Expr { expr } = p {
                        node_accesses(expr, &mut acc)
                    }
                }),
                _ => {}
            }
            for (t, a) in acc {
                found.push((path.to_string(), t, a));
            }
        });
        for (param, target_name, accessor) in found {
            let Some(target) = id_by_name.get(target_name.as_str()) else { continue };
            if accessor == Accessor::Item && !lineage_intact(ir, &r.modes, target, &n.id) {
                r.diagnostics.push(IrDiagnostic {
                    severity: Severity::Warning,
                    code: "D001".into(),
                    message: format!(
                        "$('{target_name}').item needs paired-item lineage, but every path from '{target}' passes a node that runs once over all items; use .first()/.all() or set pairedItem"
                    ),
                    node: Some(n.id.clone()),
                    param: Some(param.clone()),
                });
            }
            r.refs.push(ResolvedRef { node: n.id.clone(), target: (*target).to_string(), accessor, param });
        }
    }
    r.refs.sort();
    r.refs.dedup();
    r
}

/// True if `to` can be reached from `from` without passing a lineage-breaking node.
fn lineage_intact(ir: &IrWorkflow, modes: &BTreeMap<String, ItemMode>, from: &str, to: &str) -> bool {
    if from == to {
        return true;
    }
    let mut seen = BTreeSet::new();
    let mut q = VecDeque::from([from.to_string()]);
    while let Some(x) = q.pop_front() {
        if !seen.insert(x.clone()) {
            continue;
        }
        for e in ir.edges.iter().filter(|e| e.src == x) {
            if e.dst == to {
                return true;
            }
            if modes.get(&e.dst).is_some_and(|m| m.keeps_lineage()) {
                q.push_back(e.dst.clone());
            }
        }
    }
    false
}
