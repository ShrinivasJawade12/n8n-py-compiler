//! Behaviour-preserving optimization passes. Each takes the IR and returns a list of
//! human-readable changes (empty ⇒ no change).
use super::consteval::{eval, is_literal, js_to_string, to_expr};
use super::util::{bypass, removable, remove_node};
use crate::analysis::{cfg::Cfg, dataflow};
use crate::frontend::expr_parser::{analyze, Expr, ExprInfo, TplPart};
use crate::ir::{IrSharedExpr, IrTplPart, IrValue, IrWorkflow, NodeKind};
use serde_json::Value;
use std::collections::BTreeMap;

fn map_values(ir: &mut IrWorkflow, f: &mut dyn FnMut(&str, &str, &mut IrValue) -> bool) -> Vec<String> {
    fn go(node: &str, path: &str, v: &mut IrValue, f: &mut dyn FnMut(&str, &str, &mut IrValue) -> bool, out: &mut Vec<String>) {
        if f(node, path, v) {
            out.push(format!("{node}.{path}"));
        }
        match v {
            IrValue::List { items } => items.iter_mut().enumerate().for_each(|(i, x)| go(node, &format!("{path}[{i}]"), x, f, out)),
            IrValue::Map { entries } => entries.iter_mut().for_each(|p| go(node, &format!("{path}.{}", p.name), &mut p.value, f, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for n in &mut ir.nodes {
        // Code-node source is program text, not data; never rewrite it here.
        if n.op == "data.code" {
            continue;
        }
        let id = n.id.clone();
        for p in &mut n.params {
            go(&id, &p.name.clone(), &mut p.value, f, &mut out);
        }
    }
    out
}

/// Fold constant sub-expressions and apply short-circuit identities.
pub fn simplify(e: &Expr) -> Expr {
    let s = |x: &Expr| Box::new(simplify(x));
    let out = match e {
        Expr::Binary { op, l, r } => {
            let (l, r) = (simplify(l), simplify(r));
            if is_literal(&l) {
                let lv = eval(&l);
                match (op.as_str(), lv) {
                    ("&&", Some(v)) => return if super::consteval::truthy(&v) { r } else { l },
                    ("||", Some(v)) => return if super::consteval::truthy(&v) { l } else { r },
                    ("??", Some(v)) => return if v.is_null() { r } else { l },
                    _ => {}
                }
            }
            Expr::Binary { op: op.clone(), l: l.into(), r: r.into() }
        }
        Expr::Cond { test, cons, alt } => {
            let t = simplify(test);
            if let Some(v) = is_literal(&t).then(|| eval(&t)).flatten() {
                return if super::consteval::truthy(&v) { simplify(cons) } else { simplify(alt) };
            }
            Expr::Cond { test: t.into(), cons: s(cons), alt: s(alt) }
        }
        Expr::Unary { op, expr } => Expr::Unary { op: op.clone(), expr: s(expr) },
        Expr::Member { obj, prop, optional } => Expr::Member { obj: s(obj), prop: prop.clone(), optional: *optional },
        Expr::Index { obj, index, optional } => Expr::Index { obj: s(obj), index: s(index), optional: *optional },
        Expr::Call { callee, args, optional } => {
            Expr::Call { callee: s(callee), args: args.iter().map(simplify).collect(), optional: *optional }
        }
        Expr::Array { items } => Expr::Array { items: items.iter().map(simplify).collect() },
        Expr::Template { parts } => {
            let mut out: Vec<TplPart> = Vec::new();
            for p in parts {
                let p = match p {
                    TplPart::Expr { e } => {
                        let e = simplify(e);
                        match eval(&e).as_ref().and_then(js_to_string) {
                            Some(v) if is_literal(&e) => TplPart::Str { v },
                            _ => TplPart::Expr { e },
                        }
                    }
                    other => other.clone(),
                };
                match (out.last_mut(), &p) {
                    (Some(TplPart::Str { v: a }), TplPart::Str { v: b }) => a.push_str(b),
                    _ => out.push(p),
                }
            }
            Expr::Template { parts: out }
        }
        other => other.clone(),
    };
    match eval(&out).and_then(|v| to_expr(&v)) {
        Some(lit) => lit,
        None => out,
    }
}

fn reinfo(e: &Expr) -> ExprInfo {
    analyze(e)
}

/// Pass: expression simplification (partial constant folding, short-circuit identities).
pub fn expr_simplify(ir: &mut IrWorkflow) -> Vec<String> {
    map_values(ir, &mut |_, _, v| match v {
        IrValue::Expr { expr, info, .. } if !info.has_opaque => {
            let s = simplify(expr);
            if &s != expr {
                *info = reinfo(&s);
                *expr = s;
                true
            } else {
                false
            }
        }
        IrValue::Template { parts, info, .. } if !info.has_opaque => {
            let mut changed = false;
            for p in parts.iter_mut() {
                if let IrTplPart::Expr { expr } = p {
                    let s = simplify(expr);
                    if &s != expr {
                        *expr = s;
                        changed = true;
                    }
                }
            }
            if changed {
                let mut i = ExprInfo::default();
                for p in parts.iter() {
                    if let IrTplPart::Expr { expr } = p {
                        let x = reinfo(expr);
                        i.node_refs.extend(x.node_refs);
                        i.json_paths.extend(x.json_paths);
                        i.env_vars.extend(x.env_vars);
                        i.dollar_vars.extend(x.dollar_vars);
                        i.uses_item |= x.uses_item;
                        i.impure |= x.impure;
                    }
                }
                *info = i;
            }
            changed
        }
        _ => false,
    })
}

/// Pass: constant folding — parameters whose expression is fully constant become constants.
/// Templates fold only when every part converts to a string exactly as JS would.
pub fn const_fold(ir: &mut IrWorkflow) -> Vec<String> {
    map_values(ir, &mut |_, _, v| {
        let folded: Option<Value> = match v {
            IrValue::Expr { expr, .. } if is_literal(expr) => eval(expr),
            IrValue::Template { parts, .. } => {
                // Inline constant parts, merge adjacent literals; fold fully if nothing dynamic remains.
                let mut merged: Vec<IrTplPart> = Vec::new();
                for p in parts.iter() {
                    let p = match p {
                        IrTplPart::Expr { expr } if is_literal(expr) => match eval(expr).as_ref().and_then(js_to_string) {
                            Some(x) => IrTplPart::Lit { v: x },
                            None => p.clone(),
                        },
                        _ => p.clone(),
                    };
                    match (merged.last_mut(), &p) {
                        (Some(IrTplPart::Lit { v: a }), IrTplPart::Lit { v: b }) => a.push_str(b),
                        _ => merged.push(p),
                    }
                }
                match merged.as_slice() {
                    [] => Some(Value::String(String::new())),
                    [IrTplPart::Lit { v }] => Some(Value::String(v.clone())),
                    _ if merged != *parts => {
                        *parts = merged;
                        return true;
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        match folded {
            Some(c) => {
                *v = IrValue::Const { v: c };
                true
            }
            None => false,
        }
    })
}

/// Pass: dead-node elimination — nodes no trigger can reach and nothing references.
pub fn dead_nodes(ir: &mut IrWorkflow) -> Vec<String> {
    if ir.triggers.is_empty() {
        return vec![];
    }
    let df = dataflow::analyze(ir);
    let reach = Cfg::build(ir).reachable(ir);
    let dead: Vec<String> = ir
        .nodes
        .iter()
        .filter(|n| n.kind != NodeKind::Trigger && !reach.contains(&n.id) && !df.is_referenced(&n.id))
        .map(|n| n.id.clone())
        .collect();
    for d in &dead {
        remove_node(ir, d);
    }
    dead.into_iter().map(|d| format!("removed unreachable node {d}")).collect()
}

fn elide_where(ir: &mut IrWorkflow, what: &str, pred: impl Fn(&crate::ir::IrNode) -> bool) -> Vec<String> {
    let mut out = Vec::new();
    loop {
        let df = dataflow::analyze(ir);
        let cand: Vec<String> = ir.nodes.iter().filter(|n| pred(n) && removable(ir, &df, &n.id)).map(|n| n.id.clone()).collect();
        let mut changed = false;
        for c in cand {
            if bypass(ir, &c, 0) {
                out.push(format!("elided {what} {c}"));
                changed = true;
                break;
            }
        }
        if !changed {
            return out;
        }
    }
}

/// Pass: No-Operation nodes pass items through unchanged.
pub fn noop_elision(ir: &mut IrWorkflow) -> Vec<String> {
    elide_where(ir, "no-op", |n| n.op == "flow.noop" && !n.flags.disabled)
}

/// Pass: disabled nodes pass their input to output 0 unchanged (n8n semantics).
pub fn disabled_elision(ir: &mut IrWorkflow) -> Vec<String> {
    elide_where(ir, "disabled node", |n| n.flags.disabled && n.kind != NodeKind::Trigger)
}

/// Pass: redundant branch elimination — IF with a constant condition becomes a direct
/// connection to the branch that is always taken; Filter that always keeps items is elided.
pub fn const_branch(ir: &mut IrWorkflow) -> Vec<String> {
    let mut out = Vec::new();
    loop {
        let df = dataflow::analyze(ir);
        let cand: Vec<(String, usize)> = ir
            .nodes
            .iter()
            .filter(|n| !n.flags.disabled && removable(ir, &df, &n.id))
            .filter_map(|n| match (n.op.as_str(), crate::analysis::conditions::const_condition(n)) {
                ("flow.if", Some(r)) if n.outputs.len() == 2 => Some((n.id.clone(), if r { 0 } else { 1 })),
                ("flow.filter", Some(true)) if n.outputs.len() == 1 => Some((n.id.clone(), 0)),
                _ => None,
            })
            .collect();
        let mut changed = false;
        for (id, port) in cand {
            if bypass(ir, &id, port) {
                out.push(format!("replaced constant condition {id} by output {port}"));
                changed = true;
                break;
            }
        }
        if !changed {
            return out;
        }
    }
}

fn expr_size(e: &Expr) -> usize {
    serde_json::to_string(e).map(|s| s.matches("\"k\"").count()).unwrap_or(0)
}

/// Pass: reusable-function extraction — annotate non-trivial expressions used in several
/// places so a backend can emit them once. Does not change any node.
pub fn extract_helpers(ir: &mut IrWorkflow) -> Vec<String> {
    let mut seen: BTreeMap<String, (Expr, Vec<(String, String)>)> = BTreeMap::new();
    for n in &ir.nodes {
        n.for_each_value(&mut |path, v| {
            let mut add = |e: &Expr| {
                if expr_size(e) >= 4 {
                    let key = serde_json::to_string(e).unwrap_or_default();
                    seen.entry(key).or_insert_with(|| (e.clone(), vec![])).1.push((n.id.clone(), path.to_string()));
                }
            };
            match v {
                IrValue::Expr { expr, .. } => add(expr),
                IrValue::Template { parts, .. } => parts.iter().for_each(|p| {
                    if let IrTplPart::Expr { expr } = p {
                        add(expr)
                    }
                }),
                _ => {}
            }
        });
    }
    let shared: Vec<IrSharedExpr> = seen
        .into_values()
        .filter(|(_, u)| u.len() > 1)
        .enumerate()
        .map(|(i, (expr, uses))| IrSharedExpr { id: format!("shared_expr_{i}"), expr, uses })
        .collect();
    if shared == ir.shared_exprs {
        return vec![];
    }
    let msg = shared.iter().map(|s| format!("{} used {} times", s.id, s.uses.len())).collect();
    ir.shared_exprs = shared;
    msg
}

fn pure_params(n: &crate::ir::IrNode) -> bool {
    let mut pure = true;
    n.for_each_value(&mut |_, v| match v {
        IrValue::Expr { info, .. } | IrValue::Template { info, .. } => pure &= !info.impure && !info.has_opaque,
        IrValue::Opaque { .. } => pure = false,
        _ => {}
    });
    pure
}

/// Pass: redundant operation elimination.
/// A Filter directly after an identical, pure Filter keeps every item it receives
/// (filters are idempotent over unchanged items), so the second one is redundant.
/// "Empty" Edit Fields nodes are deliberately NOT treated as identities: depending on
/// version and options they strip binary data or rebuild items, which is observable.
pub fn redundant_ops(ir: &mut IrWorkflow) -> Vec<String> {
    let mut out = Vec::new();
    loop {
        let df = dataflow::analyze(ir);
        let mut cand: Vec<(String, &str)> = Vec::new();
        for n in &ir.nodes {
            if !removable(ir, &df, &n.id) {
                continue;
            }
            if n.op == "flow.filter" && n.outputs.len() == 1 && pure_params(n) {
                let ins: Vec<_> = ir.edges.iter().filter(|e| e.dst == n.id).collect();
                if let [only] = ins.as_slice() {
                    if let Some(p) = ir.node(&only.src) {
                        let same = p.op == "flow.filter"
                            && only.src_output == 0
                            && !p.flags.disabled
                            && p.params == n.params
                            && p.source.type_version == n.source.type_version;
                        if same {
                            cand.push((n.id.clone(), "duplicate filter"));
                        }
                    }
                }
            }
        }
        let mut changed = false;
        for (id, why) in cand {
            if bypass(ir, &id, 0) {
                out.push(format!("removed {why} {id}"));
                changed = true;
                break;
            }
        }
        if !changed {
            return out;
        }
    }
}

/// Pass: dependency optimization — drop credentials, secrets, pinned data and shared
/// expressions that no remaining node uses, and record the minimal capability set the
/// generated program needs (so only required packages/modules are generated).
pub fn prune_dependencies(ir: &mut IrWorkflow) -> Vec<String> {
    let mut out = Vec::new();
    let ids: std::collections::BTreeSet<String> = ir.nodes.iter().map(|n| n.id.clone()).collect();
    let used_creds: std::collections::BTreeSet<String> = ir.nodes.iter().flat_map(|n| n.credentials.iter().cloned()).collect();
    let before = ir.credentials.len();
    ir.credentials.retain(|c| used_creds.contains(&c.key));
    for c in &mut ir.credentials {
        c.used_by.retain(|u| ids.contains(u));
    }
    if ir.credentials.len() != before {
        out.push(format!("dropped {} unused credential(s)", before - ir.credentials.len()));
    }
    let mut used_secrets = std::collections::BTreeSet::new();
    for n in &ir.nodes {
        n.for_each_value(&mut |_, v| {
            if let IrValue::Secret { key } = v {
                used_secrets.insert(key.clone());
            }
        });
    }
    let before = ir.secrets.len();
    ir.secrets.retain(|s| used_secrets.contains(&s.key));
    if ir.secrets.len() != before {
        out.push(format!("dropped {} unused secret(s)", before - ir.secrets.len()));
    }
    let before = ir.pin_data.len();
    ir.pin_data.retain(|k, _| ids.contains(k));
    if ir.pin_data.len() != before {
        out.push("dropped pinned data of removed nodes".into());
    }
    let before = ir.shared_exprs.len();
    for s in &mut ir.shared_exprs {
        s.uses.retain(|(n, _)| ids.contains(n));
    }
    ir.shared_exprs.retain(|s| s.uses.len() > 1);
    if ir.shared_exprs.len() != before {
        out.push("dropped stale shared expressions".into());
    }
    let mut req: Vec<String> = ir.nodes.iter().filter_map(|n| crate::analysis::deps::capability(&n.op)).map(String::from).collect();
    if !ir.credentials.is_empty() || !ir.secrets.is_empty() {
        req.push("secrets_from_env".into());
    }
    if ir.nodes.iter().any(|n| n.retry.enabled) {
        req.push("retry".into());
    }
    req.sort();
    req.dedup();
    if req != ir.requirements {
        out.push(format!("requirements: {}", req.join(", ")));
        ir.requirements = req;
    }
    out
}
