//! Constant evaluation with JavaScript semantics, restricted to cases whose result is
//! unambiguous. Anything uncertain returns `None` and is left for the runtime.
use crate::frontend::expr_parser::{Expr, TplPart};
use serde_json::{json, Value};

pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

pub fn num(x: f64) -> Option<Value> {
    if !x.is_finite() {
        return None;
    }
    if x.fract() == 0.0 && x.abs() < 9.0e15 {
        Some(json!(x as i64))
    } else {
        Some(json!(x))
    }
}

/// `String(v)` for primitives, only where JS and Rust formatting provably agree.
pub fn js_to_string(v: &Value) -> Option<String> {
    match v {
        Value::Bool(b) => Some(b.to_string()),
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => {
            let x = n.as_f64()?;
            if x == 0.0 {
                Some("0".into())
            } else if x.fract() == 0.0 && x.abs() < 9.0e15 {
                Some(format!("{}", x as i64))
            } else if (1e-6..1e21).contains(&x.abs()) {
                Some(format!("{x}"))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn f(v: &Value) -> Option<f64> {
    v.as_f64()
}

fn is_primitive(v: &Value) -> bool {
    !matches!(v, Value::Array(_) | Value::Object(_))
}

pub fn eval(e: &Expr) -> Option<Value> {
    Some(match e {
        Expr::Num { v } => num(*v)?,
        Expr::Str { v } => json!(v),
        Expr::Bool { v } => json!(v),
        Expr::Null => Value::Null,
        Expr::Template { parts } => {
            let mut s = String::new();
            for p in parts {
                match p {
                    TplPart::Str { v } => s.push_str(v),
                    TplPart::Expr { e } => s.push_str(&js_to_string(&eval(e)?)?),
                }
            }
            json!(s)
        }
        Expr::Array { items } => {
            let mut out = Vec::new();
            for i in items {
                let v = eval(i)?;
                if !is_primitive(&v) {
                    return None;
                }
                out.push(v);
            }
            Value::Array(out)
        }
        Expr::Unary { op, expr } => {
            let v = eval(expr)?;
            match op.as_str() {
                "!" => json!(!truthy(&v)),
                "-" => num(-f(&v)?)?,
                "+" if v.is_number() => v,
                "typeof" => json!(match v {
                    Value::Null => "object",
                    Value::Bool(_) => "boolean",
                    Value::Number(_) => "number",
                    Value::String(_) => "string",
                    _ => return None,
                }),
                _ => return None,
            }
        }
        Expr::Binary { op, l, r } => match op.as_str() {
            "&&" => {
                let a = eval(l)?;
                if truthy(&a) {
                    eval(r)?
                } else {
                    a
                }
            }
            "||" => {
                let a = eval(l)?;
                if truthy(&a) {
                    a
                } else {
                    eval(r)?
                }
            }
            "??" => {
                let a = eval(l)?;
                if a.is_null() {
                    eval(r)?
                } else {
                    a
                }
            }
            _ => {
                let (a, b) = (eval(l)?, eval(r)?);
                if !is_primitive(&a) || !is_primitive(&b) {
                    return None;
                }
                binary(op, &a, &b)?
            }
        },
        Expr::Cond { test, cons, alt } => {
            if truthy(&eval(test)?) {
                eval(cons)?
            } else {
                eval(alt)?
            }
        }
        Expr::Member { obj, prop, optional: false } if prop == "length" => match eval(obj)? {
            Value::String(s) => json!(s.encode_utf16().count()),
            Value::Array(a) => json!(a.len()),
            _ => return None,
        },
        Expr::Call { callee, args, optional: false } if args.is_empty() => {
            let Expr::Member { obj, prop, optional: false } = callee.as_ref() else { return None };
            let Value::String(s) = eval(obj)? else { return None };
            if !s.is_ascii() {
                return None;
            }
            match prop.as_str() {
                "toUpperCase" => json!(s.to_ascii_uppercase()),
                "toLowerCase" => json!(s.to_ascii_lowercase()),
                "trim" => json!(s.trim()),
                _ => return None,
            }
        }
        _ => return None,
    })
}

fn binary(op: &str, a: &Value, b: &Value) -> Option<Value> {
    let same_type = std::mem::discriminant(a) == std::mem::discriminant(b);
    Some(match op {
        "+" => match (a, b) {
            (Value::Number(_), Value::Number(_)) => num(f(a)? + f(b)?)?,
            (Value::String(_), _) | (_, Value::String(_)) => json!(format!("{}{}", js_to_string(a)?, js_to_string(b)?)),
            _ => return None,
        },
        "-" | "*" | "/" | "%" | "**" => {
            let (x, y) = (f(a)?, f(b)?);
            num(match op {
                "-" => x - y,
                "*" => x * y,
                "/" => x / y,
                "%" => x % y,
                _ => x.powf(y),
            })?
        }
        "===" => json!(strict_eq(a, b)),
        "!==" => json!(!strict_eq(a, b)),
        "==" if same_type => json!(strict_eq(a, b)),
        "!=" if same_type => json!(!strict_eq(a, b)),
        "<" | ">" | "<=" | ">=" => {
            let ord = match (a, b) {
                (Value::Number(_), Value::Number(_)) => f(a)?.partial_cmp(&f(b)?)?,
                (Value::String(x), Value::String(y)) if x.is_ascii() && y.is_ascii() => x.cmp(y),
                _ => return None,
            };
            json!(match op {
                "<" => ord.is_lt(),
                ">" => ord.is_gt(),
                "<=" => ord.is_le(),
                _ => ord.is_ge(),
            })
        }
        _ => return None,
    })
}

fn strict_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(_), Value::Number(_)) => a.as_f64() == b.as_f64(),
        _ => a == b,
    }
}

pub fn to_expr(v: &Value) -> Option<Expr> {
    Some(match v {
        Value::Null => Expr::Null,
        Value::Bool(b) => Expr::Bool { v: *b },
        Value::Number(n) => Expr::Num { v: n.as_f64()? },
        Value::String(s) => Expr::Str { v: s.clone() },
        Value::Array(a) => Expr::Array { items: a.iter().map(to_expr).collect::<Option<_>>()? },
        Value::Object(_) => return None,
    })
}

pub fn is_literal(e: &Expr) -> bool {
    match e {
        Expr::Num { .. } | Expr::Str { .. } | Expr::Bool { .. } | Expr::Null => true,
        Expr::Array { items } => items.iter().all(is_literal),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::expr_parser::parse_expr;

    fn ev(s: &str) -> Option<Value> {
        eval(&parse_expr(s).unwrap())
    }

    #[test]
    fn js_semantics() {
        assert_eq!(ev("1 + 2 * 3"), Some(json!(7)));
        assert_eq!(ev("'a' + 1"), Some(json!("a1")));
        assert_eq!(ev("'a' + 1.5"), Some(json!("a1.5")));
        assert_eq!(ev("0.1 + 0.2"), Some(json!(0.30000000000000004)));
        assert_eq!(ev("7 % 4"), Some(json!(3)));
        assert_eq!(ev("2 ** 10"), Some(json!(1024)));
        assert_eq!(ev("'' || 'x'"), Some(json!("x")));
        assert_eq!(ev("0 ?? 5"), Some(json!(0)));
        assert_eq!(ev("null ?? 5"), Some(json!(5)));
        assert_eq!(ev("3 > 2 ? 'y' : 'n'"), Some(json!("y")));
        assert_eq!(ev("'héllo'.length"), Some(json!(5)));
        assert_eq!(ev("'abc'.toUpperCase()"), Some(json!("ABC")));
        assert_eq!(ev("`n=${1+1}`"), Some(json!("n=2")));
        assert_eq!(ev("-0 + ''"), Some(json!("0")));
    }

    #[test]
    fn refuses_uncertain() {
        for s in ["1 / 0", "'1' == 1", "[1] + 1", "$json.a + 1", "1e21 + ''", "'é' < 'z'", "Math.random()", "'x'.toUpperCase(1)", "{a:1}"]
        {
            assert_eq!(ev(s), None, "{s}");
        }
    }
}
