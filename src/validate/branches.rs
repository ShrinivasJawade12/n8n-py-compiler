//! Branch-coverage test cases derived from IF / Filter conditions.
//!
//! For a condition node fed directly by a trigger whose conditions compare `$json.<path>`
//! with constants, the compiler constructs one input that must take the true branch and one
//! that must take the false branch, from n8n's documented operator semantics. The generated
//! project's tests then run the workflow on those inputs and check which output the item
//! came out of. This independently checks the condition translation and the runtime.
use crate::frontend::expr_parser::Expr;
use crate::ir::{IrNode, IrValue, IrWorkflow};
use serde_json::{json, Map, Value};

/// A filler character no realistic operand contains.
const FILL: &str = "\u{2603}";

fn json_path(e: &Expr) -> Option<Vec<String>> {
    match e {
        Expr::Ident { name } if name == "$json" => Some(vec![]),
        Expr::Member { obj, prop, .. } => {
            let mut p = json_path(obj)?;
            p.push(prop.clone());
            Some(p)
        }
        Expr::Index { obj, index, .. } => {
            let Expr::Str { v } = &**index else { return None };
            let mut p = json_path(obj)?;
            p.push(v.clone());
            Some(p)
        }
        _ => None,
    }
}

/// `(value making the condition true, value making it false)`; `None` value = field absent.
fn values(ty: &str, op: &str, right: Option<&Value>) -> Option<(Option<Value>, Option<Value>)> {
    let num = |v: f64| Some(json!(v));
    Some(match (ty, op, right) {
        ("number", o, Some(Value::Number(b))) => {
            let b = b.as_f64()?;
            match o {
                "equals" => (num(b), num(b + 1.0)),
                "notEquals" => (num(b + 1.0), num(b)),
                "gt" => (num(b + 1.0), num(b)),
                "gte" => (num(b), num(b - 1.0)),
                "lt" => (num(b - 1.0), num(b)),
                "lte" => (num(b), num(b + 1.0)),
                _ => return None,
            }
        }
        ("string", o, Some(Value::String(b))) => {
            let s = |x: String| Some(Value::String(x));
            match o {
                "equals" => (s(b.clone()), s(format!("{b}{FILL}"))),
                "notEquals" => (s(format!("{b}{FILL}")), s(b.clone())),
                "contains" if !b.is_empty() => (s(format!("{FILL}{b}{FILL}")), s(FILL.into())),
                "notContains" if !b.is_empty() => (s(FILL.into()), s(format!("{FILL}{b}{FILL}"))),
                "startsWith" if !b.is_empty() => (s(format!("{b}{FILL}")), s(format!("{FILL}{b}"))),
                "endsWith" if !b.is_empty() => (s(format!("{FILL}{b}")), s(format!("{b}{FILL}"))),
                _ => return None,
            }
        }
        ("string", "empty", None) => (Some(json!("")), Some(json!(FILL))),
        ("string", "notEmpty", None) => (Some(json!(FILL)), Some(json!(""))),
        ("boolean", "true", None) => (Some(json!(true)), Some(json!(false))),
        ("boolean", "false", None) => (Some(json!(false)), Some(json!(true))),
        ("boolean", "equals", Some(Value::Bool(b))) => (Some(json!(*b)), Some(json!(!*b))),
        ("boolean", "notEquals", Some(Value::Bool(b))) => (Some(json!(!*b)), Some(json!(*b))),
        (_, "exists", None) => (Some(json!(FILL)), None),
        (_, "notExists", None) => (None, Some(json!(FILL))),
        _ => return None,
    })
}

struct Cond {
    path: Vec<String>,
    ty: String,
    op: String,
    right: Option<Value>,
    yes: Option<Value>,
    no: Option<Value>,
}

struct Block {
    and: bool,
    case_sensitive: bool,
    conds: Vec<Cond>,
}

/// Parse an n8n v2 condition block (`{conditions: [...], combinator, options}`) whose
/// operands are `$json.<path>` against constants.
fn block(conds: &IrValue) -> Option<Block> {
    let mut case_sensitive = true;
    if let Some(IrValue::Map { entries }) = conds.get("options") {
        for e in entries {
            match (&e.value, e.name.as_str()) {
                (IrValue::Const { v: Value::Bool(b) }, "caseSensitive") => case_sensitive = *b,
                (IrValue::Const { v: Value::String(s) }, "typeValidation") if s == "strict" => {}
                (IrValue::Const { .. }, "leftValue" | "version") => {}
                // Loose type validation or runtime-computed options: outcome not derivable.
                _ => return None,
            }
        }
    }
    let and = match conds.get("combinator").and_then(|v| v.as_const()) {
        None => true,
        Some(Value::String(s)) => s == "and",
        _ => return None,
    };
    let IrValue::List { items } = conds.get("conditions")? else { return None };
    let mut out: Vec<Cond> = vec![];
    for c in items {
        let op = c.get("operator")?;
        let ty = op.get("type")?.as_const()?.as_str()?.to_string();
        let operation = op.get("operation")?.as_const()?.as_str()?.to_string();
        let IrValue::Expr { expr, .. } = c.get("leftValue")? else { return None };
        let path = json_path(expr)?;
        if path.is_empty() || out.iter().any(|o| o.path != path && (o.path.starts_with(&path) || path.starts_with(&o.path))) {
            return None;
        }
        let unary = matches!(operation.as_str(), "true" | "false" | "empty" | "notEmpty" | "exists" | "notExists");
        let right = if unary {
            None
        } else {
            match c.get("rightValue") {
                None => None,
                Some(v) => Some(v.as_const()?.clone()),
            }
        };
        let (yes, no) = values(&ty, &operation, right.as_ref())?;
        out.push(Cond { path, ty, op: operation, right, yes, no });
    }
    (!out.is_empty()).then_some(Block { and, case_sensitive, conds: out })
}

/// Legacy operator names (IF v1, Switch v1/v2) -> filter-component names.
fn legacy_op(ty: &str, op: &str) -> Option<&'static str> {
    Some(match (ty, op) {
        (_, "equal") => "equals",
        (_, "notEqual") => "notEquals",
        ("string", "contains") => "contains",
        ("string", "notContains") => "notContains",
        ("string", "startsWith") => "startsWith",
        ("string", "endsWith") => "endsWith",
        ("string", "isEmpty") => "empty",
        ("string", "isNotEmpty") => "notEmpty",
        ("number", "smaller") => "lt",
        ("number", "smallerEqual") => "lte",
        ("number", "larger") => "gt",
        ("number", "largerEqual") => "gte",
        _ => return None,
    })
}

fn legacy_cond(ty: &str, op: &str, left: &IrValue, right: Option<&IrValue>) -> Option<Cond> {
    let operation = legacy_op(ty, op)?.to_string();
    let IrValue::Expr { expr, .. } = left else { return None };
    let path = json_path(expr)?;
    if path.is_empty() {
        return None;
    }
    let unary = matches!(operation.as_str(), "empty" | "notEmpty");
    let right = if unary { None } else { Some(right?.as_const()?.clone()) };
    // Legacy comparisons coerce types; only same-typed operands are predicted here.
    match (ty, right.as_ref()) {
        ("string", Some(Value::String(_))) | ("number", Some(Value::Number(_))) | ("boolean", Some(Value::Bool(_))) | ("string", None) => {}
        _ => return None,
    }
    let (yes, no) = values(ty, &operation, right.as_ref())?;
    Some(Cond { path, ty: ty.into(), op: operation, right, yes, no })
}

/// IF v1: `conditions: {string: [{value1, operation, value2}], number: [...], boolean: [...]}`.
fn legacy_block(n: &IrNode) -> Option<Block> {
    let and = match n.param("combineOperation").and_then(|v| v.as_const()) {
        None => true,
        Some(Value::String(s)) => s == "all",
        _ => return None,
    };
    let IrValue::Map { entries } = n.param("conditions")? else { return None };
    let mut conds: Vec<Cond> = vec![];
    for e in entries {
        if !matches!(e.name.as_str(), "string" | "number" | "boolean") {
            return None;
        }
        let IrValue::List { items } = &e.value else { return None };
        for row in items {
            let op = row.get("operation").map_or(Some("equal"), |v| v.as_const().and_then(|v| v.as_str()))?;
            let c = legacy_cond(&e.name, op, row.get("value1")?, row.get("value2"))?;
            if conds.iter().any(|o| o.path != c.path && (o.path.starts_with(&c.path) || c.path.starts_with(&o.path))) {
                return None;
            }
            conds.push(c);
        }
    }
    (!conds.is_empty()).then_some(Block { and, case_sensitive: true, conds })
}

fn lookup<'a>(item: &'a Map<String, Value>, path: &[String]) -> Option<&'a Value> {
    let (first, rest) = path.split_first()?;
    let mut cur = item.get(first)?;
    for p in rest {
        cur = cur.as_object()?.get(p)?;
    }
    Some(cur)
}

/// n8n's operator semantics (strict type validation) for the values this module generates.
/// `None` = cannot predict (missing field, unexpected type).
fn holds(c: &Cond, item: &Map<String, Value>, case_sensitive: bool) -> Option<bool> {
    let v = lookup(item, &c.path);
    match c.op.as_str() {
        "exists" => return Some(v.is_some_and(|v| !v.is_null())),
        "notExists" => return Some(v.is_none_or(|v| v.is_null())),
        _ => {}
    }
    let v = v?;
    Some(match (c.ty.as_str(), v, c.right.as_ref()) {
        ("number", Value::Number(a), Some(Value::Number(b))) => {
            let (a, b) = (a.as_f64()?, b.as_f64()?);
            match c.op.as_str() {
                "equals" => a == b,
                "notEquals" => a != b,
                "gt" => a > b,
                "gte" => a >= b,
                "lt" => a < b,
                "lte" => a <= b,
                _ => return None,
            }
        }
        ("string", Value::String(a), r) => {
            let low = |s: &str| if case_sensitive { s.to_string() } else { s.to_lowercase() };
            let a = low(a);
            match (c.op.as_str(), r) {
                ("empty", None) => a.is_empty(),
                ("notEmpty", None) => !a.is_empty(),
                (o, Some(Value::String(b))) => {
                    let b = low(b);
                    match o {
                        "equals" => a == b,
                        "notEquals" => a != b,
                        "contains" => a.contains(&b),
                        "notContains" => !a.contains(&b),
                        "startsWith" => a.starts_with(&b),
                        "endsWith" => a.ends_with(&b),
                        _ => return None,
                    }
                }
                _ => return None,
            }
        }
        ("boolean", Value::Bool(a), r) => match (c.op.as_str(), r) {
            ("true", None) => *a,
            ("false", None) => !*a,
            ("equals", Some(Value::Bool(b))) => a == b,
            ("notEquals", Some(Value::Bool(b))) => a != b,
            _ => return None,
        },
        _ => return None,
    })
}

fn block_holds(b: &Block, item: &Map<String, Value>) -> Option<bool> {
    let rs: Option<Vec<bool>> = b.conds.iter().map(|c| holds(c, item, b.case_sensitive)).collect();
    let rs = rs?;
    Some(if b.and { rs.iter().all(|x| *x) } else { rs.iter().any(|x| *x) })
}

fn put(obj: &mut Map<String, Value>, path: &[String], v: Option<&Value>) {
    let (last, parents) = path.split_last().expect("non-empty path");
    let mut cur = obj;
    for p in parents {
        let e = cur.entry(p.clone()).or_insert_with(|| json!({}));
        if !e.is_object() {
            *e = json!({});
        }
        cur = e.as_object_mut().expect("object");
    }
    match v {
        Some(v) => {
            cur.insert(last.clone(), v.clone());
        }
        None => {
            cur.remove(last);
        }
    }
}

/// Items that should make a block true (all/first conditions hold) and false.
fn candidates(b: &Block) -> Vec<Map<String, Value>> {
    let build = |first_yes: bool, rest_yes: bool| {
        let mut j = Map::new();
        for (i, c) in b.conds.iter().enumerate() {
            let yes = if i == 0 { first_yes } else { rest_yes };
            put(&mut j, &c.path, if yes { c.yes.as_ref() } else { c.no.as_ref() });
        }
        j
    };
    if b.and {
        vec![build(true, true), build(false, true)]
    } else {
        vec![build(true, false), build(false, false)]
    }
}

fn case(n: &IrNode, item: Map<String, Value>, output: i64, label: String) -> Value {
    json!({"node": n.id, "node_name": n.name, "items": [{"json": Value::Object(item)}], "output": output, "label": label})
}

/// Node-level test cases `{node, node_name, items, output, label}`: running the node alone on
/// `items` must emit the single item on output `output` (-1 = on no output). Expected outputs
/// come from n8n's operator semantics, evaluated here independently of the Python runtime.
pub fn cases(ir: &IrWorkflow) -> Vec<Value> {
    let mut out = vec![];
    for n in &ir.nodes {
        if n.flags.disabled {
            continue;
        }
        let v1 = n.source.type_version < 2.0;
        match n.op.as_str() {
            "flow.if" | "flow.filter" => {
                let b = if v1 && n.op == "flow.if" {
                    legacy_block(n)
                } else if v1 {
                    None
                } else {
                    n.param("conditions").and_then(block)
                };
                let Some(b) = b else { continue };
                for item in candidates(&b) {
                    let Some(t) = block_holds(&b, &item) else { continue };
                    let output = match (n.op == "flow.if", t) {
                        (true, true) | (false, true) => 0,
                        (true, false) => 1,
                        (false, false) => -1,
                    };
                    out.push(case(n, item, output, format!("{} -> {}", n.name, if t { "true" } else { "false" })));
                }
            }
            "flow.switch" if n.source.type_version < 3.0 => {
                if let Some(cs) = legacy_switch(n) {
                    out.extend(cs);
                }
            }
            "flow.switch" => {
                if n.source.type_version < 3.0 || n.param("mode").and_then(|m| m.as_const()).is_some_and(|m| m != "rules") {
                    continue;
                }
                let opts = n.param("options");
                if opts.and_then(|o| o.get("allMatchingOutputs")).is_some_and(|v| v.as_const() != Some(&Value::Bool(false))) {
                    continue;
                }
                let fallback = match opts.and_then(|o| o.get("fallbackOutput")) {
                    None => Some(-1),
                    Some(v) => match v.as_const() {
                        Some(Value::String(s)) if s == "none" => Some(-1),
                        Some(Value::String(s)) if s == "extra" => None, // index known after rules are counted
                        Some(Value::Number(k)) => k.as_i64(),
                        _ => continue,
                    },
                };
                let Some(IrValue::List { items: rules }) = n.param("rules").and_then(|r| r.get("values")) else { continue };
                let blocks: Option<Vec<Block>> = rules.iter().map(|r| r.get("conditions").and_then(block)).collect();
                let Some(blocks) = blocks else { continue };
                let fb = fallback.unwrap_or(blocks.len() as i64);
                // Start from every rule's "false" values, then make rule i true.
                let mut base = Map::new();
                for b in &blocks {
                    for c in &b.conds {
                        put(&mut base, &c.path, c.no.as_ref());
                    }
                }
                let mut items = vec![(base.clone(), "fallback".to_string())];
                for (i, b) in blocks.iter().enumerate() {
                    let mut it = base.clone();
                    for c in &b.conds {
                        put(&mut it, &c.path, c.yes.as_ref());
                    }
                    items.push((it, format!("rule {i}")));
                }
                for (item, what) in items {
                    let truth: Option<Vec<bool>> = blocks.iter().map(|b| block_holds(b, &item)).collect();
                    let Some(truth) = truth else { continue };
                    let output = truth.iter().position(|x| *x).map_or(fb, |i| i as i64);
                    out.push(case(n, item, output, format!("{} -> {what}", n.name)));
                }
            }
            _ => {}
        }
    }
    out
}

/// Switch v1/v2 in rules mode: `value1` compared with each rule's `value2`; first match wins.
fn legacy_switch(n: &IrNode) -> Option<Vec<Value>> {
    if n.param("mode").and_then(|m| m.as_const()).is_some_and(|m| m != "rules") {
        return None;
    }
    let ty = match n.param("dataType").map(|v| v.as_const()) {
        None => "number".to_string(),
        Some(Some(Value::String(s))) => s.clone(),
        _ => return None,
    };
    let left = n.param("value1")?;
    let IrValue::List { items: rules } = n.param("rules")?.get("rules")? else { return None };
    let mut conds = vec![];
    let mut outputs = vec![];
    for r in rules {
        let op = r.get("operation").map_or(Some("equal"), |v| v.as_const().and_then(|v| v.as_str()))?;
        conds.push(legacy_cond(&ty, op, left, r.get("value2"))?);
        outputs.push(match r.get("output") {
            None => 0,
            Some(v) => v.as_const()?.as_i64()?,
        });
    }
    let fallback = match n.param("fallbackOutput") {
        None => -1,
        Some(v) => v.as_const()?.as_i64()?,
    };
    let n_out = n.outputs.len() as i64;
    let route = |k: i64| if (0..n_out).contains(&k) { k } else { -1 };
    let mut items: Vec<(Map<String, Value>, String)> = vec![];
    for (i, c) in conds.iter().enumerate() {
        let mut it = Map::new();
        put(&mut it, &c.path, c.yes.as_ref());
        items.push((it, format!("rule {i}")));
    }
    // An input no rule matches: every rule's "false" value is a candidate.
    for c in &conds {
        let mut it = Map::new();
        put(&mut it, &c.path, c.no.as_ref());
        items.push((it, "fallback".into()));
    }
    let mut out = vec![];
    let mut seen = std::collections::BTreeSet::new();
    for (item, what) in items {
        let truth: Option<Vec<bool>> = conds.iter().map(|c| holds(c, &item, true)).collect();
        let Some(truth) = truth else { continue };
        let output = truth.iter().position(|x| *x).map_or(route(fallback), |i| route(outputs[i]));
        if seen.insert(serde_json::to_string(&item).unwrap_or_default()) {
            out.push(case(n, item, output, format!("{} -> {what}", n.name)));
        }
    }
    Some(out)
}
