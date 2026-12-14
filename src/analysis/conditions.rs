//! Static evaluation of n8n v2 condition blocks (IF / Filter) when all operands are constants.
use crate::ir::IrValue;
use serde_json::Value;

pub fn cs(v: Option<&IrValue>) -> Option<&Value> {
    v.and_then(|x| x.as_const())
}

/// Evaluate an n8n v2 condition block when every operand is a constant.
pub fn const_condition(n: &crate::ir::IrNode) -> Option<bool> {
    if n.source.type_version < 2.0 {
        return None;
    }
    let conds = n.param("conditions")?;
    // Real exports store options as expressions (e.g. caseSensitive = `{{!$parameter.options.ignoreCase}}`);
    // anything not a literal constant makes the outcome unknown.
    let opts = conds.get("options");
    let case_sensitive = match opts.and_then(|o| o.get("caseSensitive")) {
        None => true,
        Some(IrValue::Const { v: Value::Bool(b) }) => *b,
        Some(_) => return None,
    };
    if n.param("options").and_then(|o| o.get("ignoreCase")).is_some_and(|v| v.as_const() != Some(&Value::Bool(false))) {
        return None;
    }
    match opts.and_then(|o| o.get("typeValidation")) {
        None => {}
        Some(IrValue::Const { v: Value::String(s) }) if s == "strict" => {}
        Some(_) => return None,
    }
    if n.param("looseTypeValidation").is_some_and(|v| v.as_const() != Some(&Value::Bool(false))) {
        return None;
    }
    let IrValue::List { items } = conds.get("conditions")? else { return None };
    if items.is_empty() {
        return None;
    }
    let and = cs(conds.get("combinator")).and_then(|v| v.as_str()).unwrap_or("and") == "and";
    let mut results = Vec::new();
    for c in items {
        let op = c.get("operator")?;
        let ty = cs(op.get("type"))?.as_str()?;
        let operation = cs(op.get("operation"))?.as_str()?;
        let l = cs(c.get("leftValue"))?;
        let r = if matches!(operation, "true" | "false") { None } else { Some(cs(c.get("rightValue"))?) };
        let res = match (ty, operation, l, r) {
            ("boolean", "true", Value::Bool(b), None) => *b,
            ("boolean", "false", Value::Bool(b), None) => !*b,
            ("boolean", "equals", Value::Bool(a), Some(Value::Bool(b))) => a == b,
            ("boolean", "notEquals", Value::Bool(a), Some(Value::Bool(b))) => a != b,
            ("number", o, Value::Number(a), Some(Value::Number(b))) => {
                let (a, b) = (a.as_f64()?, b.as_f64()?);
                match o {
                    "equals" => a == b,
                    "notEquals" => a != b,
                    "gt" => a > b,
                    "gte" => a >= b,
                    "lt" => a < b,
                    "lte" => a <= b,
                    _ => return None,
                }
            }
            ("string", o, Value::String(a), Some(Value::String(b))) => {
                if !(case_sensitive || a.is_ascii() && b.is_ascii()) {
                    return None;
                }
                let (a, b) = if case_sensitive { (a.clone(), b.clone()) } else { (a.to_ascii_lowercase(), b.to_ascii_lowercase()) };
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
        };
        results.push(res);
    }
    Some(if and { results.iter().all(|x| *x) } else { results.iter().any(|x| *x) })
}
