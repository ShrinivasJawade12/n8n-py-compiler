//! Type analysis over a small lattice. Unknown is the default; only definite conflicts warn.
use super::dataflow::DataFlow;
use crate::diagnostics::Severity;
use crate::frontend::expr_parser::Expr;
use crate::ir::{IrDiagnostic, IrNode, IrValue, IrWorkflow};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ty {
    Unknown,
    Null,
    Boolean,
    Number,
    String,
    Array,
    Object,
}

impl Ty {
    pub fn of_json(v: &Value) -> Ty {
        match v {
            Value::Null => Ty::Null,
            Value::Bool(_) => Ty::Boolean,
            Value::Number(_) => Ty::Number,
            Value::String(_) => Ty::String,
            Value::Array(_) => Ty::Array,
            Value::Object(_) => Ty::Object,
        }
    }
    pub fn from_name(s: &str) -> Ty {
        match s {
            "string" => Ty::String,
            "number" => Ty::Number,
            "boolean" => Ty::Boolean,
            "array" => Ty::Array,
            "object" => Ty::Object,
            _ => Ty::Unknown,
        }
    }
}

const STRING_METHODS: &[&str] = &[
    "toUpperCase",
    "toLowerCase",
    "trim",
    "join",
    "toString",
    "toISO",
    "toFormat",
    "replace",
    "replaceAll",
    "slice",
    "substring",
    "padStart",
    "padEnd",
    "toFixed",
];
const NUMBER_METHODS: &[&str] = &["indexOf", "getTime", "toMillis", "round", "floor", "ceil", "abs", "parseInt", "parseFloat"];
const BOOL_METHODS: &[&str] = &["includes", "startsWith", "endsWith", "isEmpty", "some", "every", "hasOwnProperty"];
const ARRAY_METHODS: &[&str] = &["map", "filter", "split", "all", "keys", "values", "entries", "concat", "sort", "reverse"];

/// Infer the JS type of an expression where it is determined by its shape.
pub fn infer(e: &Expr) -> Ty {
    match e {
        Expr::Num { .. } => Ty::Number,
        Expr::Str { .. } | Expr::Template { .. } => Ty::String,
        Expr::Bool { .. } => Ty::Boolean,
        Expr::Null => Ty::Null,
        Expr::Array { .. } => Ty::Array,
        Expr::Object { .. } => Ty::Object,
        Expr::Unary { op, expr } => match op.as_str() {
            "!" => Ty::Boolean,
            "-" | "+" => Ty::Number,
            "typeof" => Ty::String,
            _ => {
                let _ = expr;
                Ty::Unknown
            }
        },
        Expr::Binary { op, l, r } => match op.as_str() {
            "==" | "!=" | "===" | "!==" | "<" | ">" | "<=" | ">=" | "in" | "instanceof" => Ty::Boolean,
            "-" | "*" | "/" | "%" | "**" => Ty::Number,
            "+" => match (infer(l), infer(r)) {
                (Ty::String, _) | (_, Ty::String) => Ty::String,
                (Ty::Number, Ty::Number) => Ty::Number,
                _ => Ty::Unknown,
            },
            _ => {
                let (a, b) = (infer(l), infer(r));
                if a == b {
                    a
                } else {
                    Ty::Unknown
                }
            }
        },
        Expr::Cond { cons, alt, .. } => {
            let (a, b) = (infer(cons), infer(alt));
            if a == b {
                a
            } else {
                Ty::Unknown
            }
        }
        Expr::Member { prop, .. } if prop == "length" => Ty::Number,
        Expr::Call { callee, .. } => match callee.as_ref() {
            Expr::Member { prop, .. } if STRING_METHODS.contains(&prop.as_str()) => Ty::String,
            Expr::Member { prop, .. } if NUMBER_METHODS.contains(&prop.as_str()) => Ty::Number,
            Expr::Member { prop, .. } if BOOL_METHODS.contains(&prop.as_str()) => Ty::Boolean,
            Expr::Member { prop, .. } if ARRAY_METHODS.contains(&prop.as_str()) => Ty::Array,
            Expr::Ident { name } if name == "String" => Ty::String,
            Expr::Ident { name } if name == "Number" || name == "parseInt" || name == "parseFloat" => Ty::Number,
            Expr::Ident { name } if name == "Boolean" => Ty::Boolean,
            _ => Ty::Unknown,
        },
        _ => Ty::Unknown,
    }
}

pub fn value_type(v: &IrValue) -> Ty {
    match v {
        IrValue::Const { v } => Ty::of_json(v),
        IrValue::Expr { expr, .. } => infer(expr),
        IrValue::Template { .. } => Ty::String,
        IrValue::List { .. } => Ty::Array,
        IrValue::Map { .. } => Ty::Object,
        IrValue::Secret { .. } => Ty::String,
        IrValue::Opaque { .. } => Ty::Unknown,
    }
}

/// Known shape of the items a node outputs. `exhaustive` ⇒ items have exactly these fields.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Schema {
    pub fields: BTreeMap<String, Ty>,
    pub exhaustive: bool,
}

impl Schema {
    fn join(a: &Schema, b: &Schema) -> Schema {
        let mut fields = a.fields.clone();
        for (k, t) in &b.fields {
            fields
                .entry(k.clone())
                .and_modify(|x| {
                    if x != t {
                        *x = Ty::Unknown
                    }
                })
                .or_insert(*t);
        }
        Schema { fields, exhaustive: a.exhaustive && b.exhaustive }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TypeReport {
    /// Fields each Set node writes, with declared types.
    pub fields: BTreeMap<String, BTreeMap<String, Ty>>,
    /// Propagated output schema per node, where known.
    pub schemas: BTreeMap<String, Schema>,
    pub diagnostics: Vec<IrDiagnostic>,
}

fn d(code: &str, node: &str, param: &str, msg: String) -> IrDiagnostic {
    IrDiagnostic { severity: Severity::Warning, code: code.into(), message: msg, node: Some(node.into()), param: Some(param.into()) }
}

const UNARY_OPS: &[&str] = &["exists", "notExists", "empty", "notEmpty", "true", "false", "isEmpty", "isNotEmpty"];

fn check_conditions(n: &IrNode, out: &mut Vec<IrDiagnostic>) {
    let Some(conds) = n.param("conditions") else { return };
    let strict = match conds.get("options").and_then(|o| o.get("typeValidation")) {
        None => true,
        Some(v) => v.as_const().and_then(|v| v.as_str()) == Some("strict"),
    };
    let loose_param = n.param("looseTypeValidation").is_some_and(|v| v.as_const() != Some(&Value::Bool(false)));
    if !strict || loose_param {
        return;
    }
    let Some(IrValue::List { items }) = conds.get("conditions") else { return };
    for (i, c) in items.iter().enumerate() {
        let Some(op) = c.get("operator") else { continue };
        let ty = op.get("type").and_then(|v| v.as_const()).and_then(|v| v.as_str()).map(Ty::from_name).unwrap_or(Ty::Unknown);
        let operation = op.get("operation").and_then(|v| v.as_const()).and_then(|v| v.as_str()).unwrap_or("");
        if ty == Ty::Unknown {
            continue;
        }
        let mut sides = vec!["leftValue"];
        if !UNARY_OPS.contains(&operation) && op.get("singleValue").and_then(|v| v.as_const()) != Some(&Value::Bool(true)) {
            sides.push("rightValue");
        }
        for side in sides {
            let Some(v) = c.get(side) else { continue };
            let t = value_type(v);
            // n8n stores an untouched rightValue as "" — not a real conflict.
            if matches!(v, IrValue::Const { v: Value::String(s) } if s.is_empty()) {
                continue;
            }
            if t != Ty::Unknown && t != ty {
                out.push(d(
                    "T001",
                    &n.id,
                    &format!("conditions.conditions[{i}].{side}"),
                    format!("{t:?} value used with a {ty:?} '{operation}' condition; n8n strict type validation fails at runtime"),
                ));
            }
        }
    }
}

fn set_fields(n: &IrNode) -> Option<(BTreeMap<String, Ty>, bool)> {
    if n.op != "data.set" || n.source.type_version < 3.3 {
        return None;
    }
    let Some(IrValue::List { items }) = n.param("assignments").and_then(|a| a.get("assignments")) else {
        return Some((BTreeMap::new(), false));
    };
    let mut f = BTreeMap::new();
    for a in items {
        let name = a.get("name").and_then(|v| v.as_const()).and_then(|v| v.as_str());
        let ty = a.get("type").and_then(|v| v.as_const()).and_then(|v| v.as_str()).map(Ty::from_name).unwrap_or(Ty::Unknown);
        if let Some(name) = name {
            f.insert(name.to_string(), ty);
        }
    }
    let include_other = n.param("includeOtherFields").and_then(|v| v.as_const()).and_then(|v| v.as_bool()).unwrap_or(false);
    Some((f, include_other))
}

fn const_str<'a>(n: &'a IrNode, name: &str) -> Option<&'a str> {
    n.param(name)?.as_const()?.as_str()
}

/// Output schema of `n` given the joined schema of its inputs (None = unknown).
fn transfer(n: &IrNode, input: Option<&Schema>) -> Option<Schema> {
    if n.flags.disabled {
        return input.cloned();
    }
    match n.op.as_str() {
        "trigger.manual" => Some(Schema { fields: BTreeMap::new(), exhaustive: true }),
        "trigger.webhook" => Some(Schema {
            fields: [
                ("body", Ty::Unknown),
                ("headers", Ty::Object),
                ("params", Ty::Object),
                ("query", Ty::Object),
                ("webhookUrl", Ty::String),
                ("executionMode", Ty::String),
            ]
            .into_iter()
            .map(|(k, t)| (k.to_string(), t))
            .collect(),
            exhaustive: true,
        }),
        "flow.if" | "flow.switch" | "flow.filter" | "flow.noop" | "flow.wait" | "flow.loop" => input.cloned(),
        "data.set" => {
            let (own, include_other) = set_fields(n)?;
            if include_other {
                let mut s = input.cloned().unwrap_or_default();
                s.fields.extend(own);
                Some(s)
            } else {
                Some(Schema { fields: own, exhaustive: true })
            }
        }
        _ => None,
    }
}

pub fn analyze(ir: &IrWorkflow, df: &DataFlow) -> TypeReport {
    let mut r = TypeReport::default();
    for n in &ir.nodes {
        if matches!(n.op.as_str(), "flow.if" | "flow.filter" | "flow.switch") {
            check_conditions(n, &mut r.diagnostics);
        }
        if let Some((f, _)) = set_fields(n) {
            r.fields.insert(n.id.clone(), f);
        }
    }
    // Forward propagation to a fixpoint; a node's input schema is known only when every
    // predecessor's output schema is known.
    let preds = |id: &str| -> Vec<&str> { ir.edges.iter().filter(|e| e.dst == id).map(|e| e.src.as_str()).collect() };
    let input_of = |schemas: &BTreeMap<String, Schema>, id: &str| -> Option<Schema> {
        let ps = preds(id);
        let mut acc: Option<Schema> = None;
        for p in ps {
            let s = schemas.get(p)?;
            acc = Some(match acc {
                None => s.clone(),
                Some(a) => Schema::join(&a, s),
            });
        }
        acc
    };
    for _ in 0..=ir.nodes.len() {
        let mut changed = false;
        for n in &ir.nodes {
            let input = input_of(&r.schemas, &n.id);
            let out = transfer(n, input.as_ref());
            if let Some(o) = out {
                if r.schemas.get(&n.id) != Some(&o) {
                    r.schemas.insert(n.id.clone(), o);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    // T002: fields read through $json that the (exhaustive) input cannot contain.
    for n in &ir.nodes {
        let (Some(flow), Some(input)) = (df.nodes.get(&n.id), input_of(&r.schemas, &n.id)) else { continue };
        if !input.exhaustive {
            continue;
        }
        for path in &flow.json_reads {
            let top = path.split('.').next().unwrap_or(path);
            if !input.fields.contains_key(top) {
                r.diagnostics.push(d(
                    "T002",
                    &n.id,
                    "",
                    format!("reads $json.{path}, but incoming items only have fields {:?}", input.fields.keys().collect::<Vec<_>>()),
                ));
            }
        }
        // T003: input/output compatibility of specific operations.
        if n.op == "data.split_out" {
            if let Some(field) = const_str(n, "fieldToSplitOut") {
                for f in field.split(',').map(str::trim).filter(|f| !f.is_empty()) {
                    match input.fields.get(f) {
                        None => {
                            r.diagnostics.push(d("T003", &n.id, "fieldToSplitOut", format!("field '{f}' does not exist on incoming items")))
                        }
                        Some(t) if !matches!(t, Ty::Array | Ty::Unknown) => {
                            r.diagnostics.push(d("T003", &n.id, "fieldToSplitOut", format!("field '{f}' is {t:?}, not an array")))
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    // T003: merge-by-field keys must exist on exhaustive inputs.
    for n in ir.nodes.iter().filter(|n| n.op == "flow.merge") {
        let Some(IrValue::List { items }) = n.param("fieldsToMatch").and_then(|f| f.get("values")) else { continue };
        for (input_ix, key) in [(0usize, "field1"), (1, "field2")] {
            let src: Vec<&str> = ir.edges.iter().filter(|e| e.dst == n.id && e.dst_input == input_ix).map(|e| e.src.as_str()).collect();
            let Some(s) = src.first().and_then(|p| r.schemas.get(*p)) else { continue };
            if !s.exhaustive {
                continue;
            }
            for it in items {
                if let Some(f) = it.get(key).and_then(|v| v.as_const()).and_then(|v| v.as_str()) {
                    if !s.fields.contains_key(f) {
                        r.diagnostics.push(d(
                            "T003",
                            &n.id,
                            "fieldsToMatch",
                            format!("input {} has no field '{f}' to match on", input_ix + 1),
                        ));
                    }
                }
            }
        }
    }
    r
}
