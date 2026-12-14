//! Node converter registry. Each converter declares the IR operation and the n8n type
//! versions it supports, the Python packages it needs, compile-time checks of constant
//! parameters, and how to emit the body of the node's `run()` function.
//!
//! Adding a node: implement its behaviour in `runtime_py/runtime/nodes/`, add an entry here.

use super::py::{self, mcall, name, Py, Stmt};
use crate::ir::{IrNode, IrValue};
use serde_json::Value;

pub struct Converter {
    pub op: &'static str,
    /// Inclusive range of supported n8n `typeVersion`s.
    pub versions: (f64, f64),
    /// Runtime node module (`runtime/nodes/<module>.py`) and function.
    pub module: &'static str,
    pub func: &'static str,
    /// Python distribution packages required (pip names).
    pub packages: &'static [&'static str],
    /// Extra positional arguments after `version`.
    pub extra: fn(&IrNode) -> Vec<Py>,
    /// Compile-time checks on constant parameters; an `Err` makes the node unsupported.
    pub check: fn(&IrNode) -> Result<(), String>,
}

fn none(_: &IrNode) -> Vec<Py> {
    vec![]
}
fn n_outputs(n: &IrNode) -> Vec<Py> {
    vec![Py::Int(n.outputs.iter().filter(|o| *o != "error").count() as i64)]
}
fn ok(_: &IrNode) -> Result<(), String> {
    Ok(())
}

/// Constant string parameter at a dotted path (None when absent or not constant).
pub fn const_str<'a>(n: &'a IrNode, path: &str) -> Option<&'a str> {
    let mut parts = path.split('.');
    let mut cur = n.param(parts.next()?)?;
    for p in parts {
        cur = match cur {
            IrValue::Map { entries } => &entries.iter().find(|e| e.name == p)?.value,
            _ => return None,
        };
    }
    match cur {
        IrValue::Const { v: Value::String(s) } => Some(s),
        _ => None,
    }
}

fn one_of(n: &IrNode, path: &str, default: &str, allowed: &[&str], what: &str) -> Result<(), String> {
    match n.param(path.split('.').next().unwrap_or(path)) {
        None => {
            if allowed.contains(&default) {
                Ok(())
            } else {
                Err(format!("{what} '{default}' is not supported"))
            }
        }
        Some(_) => match const_str(n, path) {
            Some(v) if allowed.contains(&v) => Ok(()),
            Some(v) => Err(format!("{what} '{v}' is not supported")),
            None => Ok(()), // computed at runtime; checked there
        },
    }
}

fn check_http(n: &IrNode) -> Result<(), String> {
    one_of(n, "authentication", "none", &["none", "genericCredentialType", "predefinedCredentialType"], "authentication")?;
    if const_str(n, "authentication") == Some("predefinedCredentialType") {
        predefined_auth_kind(n)?;
    }
    if const_str(n, "authentication") == Some("genericCredentialType") {
        one_of(n, "genericAuthType", "", &["httpHeaderAuth", "httpBasicAuth", "httpQueryAuth", "httpBearerAuth"], "generic auth type")?;
    }
    one_of(n, "contentType", "json", &["json", "form-urlencoded", "raw"], "body content type")
}
fn check_merge(n: &IrNode) -> Result<(), String> {
    let v = n.source.type_version;
    if v >= 3.0 {
        one_of(n, "mode", "append", &["append", "combine", "combineByPosition", "combineByFields", "chooseBranch"], "Merge mode")?;
    } else {
        // Merge v2 / v2.1
        one_of(n, "mode", "append", &["append", "combine", "chooseBranch"], "Merge mode")?;
        one_of(n, "combinationMode", "mergeByFields", &["mergeByFields", "mergeByPosition", "multiplex"], "Merge combination mode")?;
        one_of(n, "chooseBranchMode", "waitForBoth", &["waitForBoth"], "Merge choose-branch mode")?;
    }
    one_of(n, "joinMode", "keepMatches", &["keepMatches"], "Merge join mode")?;
    one_of(n, "outputDataFrom", "both", &["both"], "Merge output")
}
fn check_merge_v1(n: &IrNode) -> Result<(), String> {
    one_of(
        n,
        "mode",
        "append",
        &["append", "passThrough", "wait", "multiplex", "mergeByIndex", "mergeByKey", "keepKeyMatches", "removeKeyMatches"],
        "Merge v1 mode",
    )?;
    one_of(n, "join", "left", &["inner", "left", "outer"], "Merge v1 join")?;
    one_of(n, "overwrite", "always", &["always", "blank", "undefined"], "Merge v1 overwrite")
}
fn check_switch_v1(n: &IrNode) -> Result<(), String> {
    one_of(n, "mode", "rules", &["rules", "expression"], "Switch mode")?;
    one_of(n, "dataType", "number", &["number", "string", "boolean", "dateTime"], "Switch data type")
}
fn check_stop(n: &IrNode) -> Result<(), String> {
    one_of(n, "errorType", "errorMessage", &["errorMessage", "errorObject"], "Stop and Error type")
}

/// Generic HTTP credential types n8n defines with a fixed `authenticate` rule.
pub const HTTP_AUTH_TYPES: &[&str] = &["httpHeaderAuth", "httpBasicAuth", "httpQueryAuth", "httpBearerAuth"];

/// Auth kind for `predefinedCredentialType`: the `nodeCredentialType` parameter, else the
/// type of the single attached credential. Only the generic HTTP types are supported.
pub fn predefined_auth_kind(n: &IrNode) -> Result<String, String> {
    let kind = match const_str(n, "nodeCredentialType") {
        Some(k) => k.to_string(),
        None if n.param("nodeCredentialType").is_some() => return Err("nodeCredentialType must be a constant".into()),
        None => {
            let prefix: Vec<&str> = n.credentials.iter().filter_map(|c| c.strip_prefix("CRED_")).collect();
            let found: Vec<&&str> =
                HTTP_AUTH_TYPES.iter().filter(|t| prefix.iter().any(|p| p.starts_with(&format!("{}_", t.to_ascii_uppercase())))).collect();
            match found.as_slice() {
                [one] => one.to_string(),
                _ => return Err("predefined credential type could not be determined (no nodeCredentialType)".into()),
            }
        }
    };
    if HTTP_AUTH_TYPES.contains(&kind.as_str()) {
        Ok(kind)
    } else {
        Err(format!("predefined credential type '{kind}' is not supported (only {})", HTTP_AUTH_TYPES.join(", ")))
    }
}
fn http_extra(n: &IrNode) -> Vec<Py> {
    match predefined_auth_kind(n) {
        Ok(k) if const_str(n, "authentication") == Some("predefinedCredentialType") => vec![py::s(&k)],
        _ => vec![],
    }
}
fn check_wait(n: &IrNode) -> Result<(), String> {
    one_of(n, "resume", "timeInterval", &["timeInterval", "specificTime"], "Wait resume mode")
}
fn check_switch(n: &IrNode) -> Result<(), String> {
    one_of(n, "mode", "rules", &["rules", "expression"], "Switch mode")
}
fn check_set(n: &IrNode) -> Result<(), String> {
    if n.source.type_version >= 3.0 {
        one_of(n, "mode", "manual", &["manual", "raw"], "Edit Fields mode")?;
    }
    Ok(())
}
fn check_webhook(n: &IrNode) -> Result<(), String> {
    one_of(n, "responseMode", "onReceived", &["onReceived", "lastNode"], "Webhook response mode")?;
    match n.param("path") {
        Some(IrValue::Const { v: Value::String(_) }) => Ok(()),
        _ => Err("Webhook path must be a constant".into()),
    }
}
fn check_schedule(n: &IrNode) -> Result<(), String> {
    match n.param("rule") {
        None => Ok(()),
        Some(v) if is_const(v) => Ok(()),
        _ => Err("Schedule rule must be constant".into()),
    }
}
fn check_code(n: &IrNode) -> Result<(), String> {
    one_of(n, "language", "javaScript", &["javaScript"], "Code language")?;
    one_of(n, "mode", "runOnceForAllItems", &["runOnceForAllItems", "runOnceForEachItem"], "Code mode")
}

pub fn is_const(v: &IrValue) -> bool {
    match v {
        IrValue::Const { .. } => true,
        IrValue::List { items } => items.iter().all(is_const),
        IrValue::Map { entries } => entries.iter().all(|e| is_const(&e.value)),
        _ => false,
    }
}

pub static REGISTRY: &[Converter] = &[
    Converter { op: "trigger.manual", versions: (1.0, 1.0), module: "triggers", func: "", packages: &[], extra: none, check: ok },
    Converter {
        op: "trigger.webhook",
        versions: (1.0, 2.1),
        module: "triggers",
        func: "",
        packages: &["fastapi", "uvicorn"],
        extra: none,
        check: check_webhook,
    },
    Converter {
        op: "trigger.schedule",
        versions: (1.0, 1.2),
        module: "triggers",
        func: "",
        packages: &[],
        extra: none,
        check: check_schedule,
    },
    Converter {
        op: "http.request",
        versions: (3.0, 4.2),
        module: "http",
        func: "request",
        packages: &["httpx"],
        extra: http_extra,
        check: check_http,
    },
    Converter { op: "flow.if", versions: (1.0, 2.2), module: "flow", func: "if_", packages: &[], extra: none, check: ok },
    Converter {
        op: "flow.switch",
        versions: (1.0, 1.0),
        module: "flow",
        func: "switch_v1",
        packages: &[],
        extra: n_outputs,
        check: check_switch_v1,
    },
    Converter {
        op: "flow.switch",
        versions: (3.0, 3.2),
        module: "flow",
        func: "switch",
        packages: &[],
        extra: n_outputs,
        check: check_switch,
    },
    Converter { op: "data.set", versions: (1.0, 3.4), module: "data", func: "set_", packages: &[], extra: none, check: check_set },
    Converter { op: "data.code", versions: (1.0, 2.0), module: "data", func: "code", packages: &[], extra: none, check: check_code },
    Converter {
        op: "flow.merge",
        versions: (1.0, 1.0),
        module: "flow",
        func: "merge_v1",
        packages: &[],
        extra: none,
        check: check_merge_v1,
    },
    Converter { op: "flow.merge", versions: (2.0, 3.1), module: "flow", func: "merge", packages: &[], extra: none, check: check_merge },
    Converter { op: "flow.loop", versions: (3.0, 3.0), module: "flow", func: "loop", packages: &[], extra: none, check: ok },
    Converter { op: "data.split_out", versions: (1.0, 1.0), module: "data", func: "split_out", packages: &[], extra: none, check: ok },
    Converter { op: "flow.filter", versions: (2.0, 2.2), module: "flow", func: "filter_", packages: &[], extra: n_outputs, check: ok },
    Converter { op: "flow.wait", versions: (1.0, 1.1), module: "flow", func: "wait", packages: &[], extra: none, check: check_wait },
    Converter { op: "flow.noop", versions: (1.0, 1.0), module: "flow", func: "noop", packages: &[], extra: none, check: ok },
    Converter {
        op: "flow.stop_and_error",
        versions: (1.0, 1.0),
        module: "flow",
        func: "stop_and_error",
        packages: &[],
        extra: none,
        check: check_stop,
    },
];

/// Find the converter for a node, or explain why there is none.
pub fn lookup(n: &IrNode) -> Result<&'static Converter, String> {
    let candidates: Vec<&Converter> = REGISTRY.iter().filter(|c| c.op == n.op).collect();
    if candidates.is_empty() {
        return Err(format!("no converter for {} ({})", n.source.n8n_type, n.op));
    }
    let v = n.source.type_version;
    let c = candidates
        .into_iter()
        .find(|c| v >= c.versions.0 - 1e-9 && v <= c.versions.1 + 1e-9)
        .ok_or_else(|| format!("{} version {v} is not supported", n.source.n8n_type))?;
    (c.check)(n)?;
    Ok(c)
}

/// Body of `async def run(ctx, inputs)` for a regular (non-trigger) converter.
pub fn run_body(c: &Converter, n: &IrNode) -> Vec<Stmt> {
    let mut args = vec![name("ctx"), name("inputs"), name("PARAMS"), py::num(n.source.type_version)];
    args.extend((c.extra)(n));
    vec![Stmt::Return(Py::Await(Box::new(mcall(c.module, c.func, args))))]
}

/// Python stub for an unsupported node (only generated with `--allow-stubs`).
pub fn stub_body(n: &IrNode, reason: &str) -> Vec<Stmt> {
    vec![Stmt::Raise(py::call(
        name("NotImplementedError"),
        vec![py::s(&format!("n8n node '{}' ({} v{}) was not migrated: {reason}", n.name, n.source.n8n_type, n.source.type_version))],
    ))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_covers_priority_ops_once_per_version_range() {
        for op in [
            "trigger.manual",
            "trigger.webhook",
            "trigger.schedule",
            "http.request",
            "flow.if",
            "flow.switch",
            "data.set",
            "data.code",
            "flow.merge",
            "flow.loop",
            "data.split_out",
            "flow.filter",
            "flow.wait",
            "flow.noop",
            "flow.stop_and_error",
        ] {
            assert!(REGISTRY.iter().any(|c| c.op == op), "{op}");
            assert!(crate::ir::builder::KNOWN_OPS.contains(&op), "{op}");
        }
        for (i, a) in REGISTRY.iter().enumerate() {
            for b in &REGISTRY[i + 1..] {
                assert!(a.op != b.op || a.versions.1 < b.versions.0 || b.versions.1 < a.versions.0, "{} overlaps", a.op);
            }
        }
    }
}
