//! Security check: no credential from the source workflow appears in any generated file.
//!
//! Independent of how the IR builder lifts secrets: this re-reads the original export,
//! collects every value that looks like a credential (by parameter name or by value shape),
//! and searches the generated project for each one.
use super::{check, Check, CheckStatus};
use crate::ir::builder::{contains_secret_text, is_secret_name, looks_like_secret_value};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

fn collect(v: &Value, key: &str, out: &mut BTreeSet<String>) {
    match v {
        Value::String(s) => {
            let s = s.strip_prefix('=').unwrap_or(s).trim();
            if s.len() < 6 || s.contains("{{") && !contains_secret_text(s) {
                return;
            }
            if is_secret_name(key) || looks_like_secret_value(s) {
                out.insert(s.to_string());
            }
            if contains_secret_text(s) {
                // Record each embedded token (e.g. inside an expression or header value).
                for w in s.split(|c: char| c.is_whitespace() || "\"'`(),}".contains(c)) {
                    if looks_like_secret_value(w)
                        || w.len() > 12 && ["sk-", "ghp_", "xoxb-", "xoxp-", "AKIA", "AIza", "github_pat_"].iter().any(|p| w.starts_with(p))
                    {
                        out.insert(w.to_string());
                    }
                }
            }
        }
        Value::Number(n) if is_secret_name(key) && n.to_string().len() >= 6 => {
            out.insert(n.to_string());
        }
        Value::Array(xs) => xs.iter().for_each(|x| collect(x, key, out)),
        Value::Object(m) => {
            // `{name: "Authorization", value: "..."}` pairs: the value's key is the pair's name.
            let pair_name = m.get("name").and_then(|n| n.as_str()).filter(|n| is_secret_name(n));
            for (k, x) in m {
                let k = if k == "value" { pair_name.unwrap_or(k) } else { k };
                collect(x, k, out);
            }
        }
        _ => {}
    }
}

/// Secret values in the source export (node parameters, notes and pinned data).
pub fn source_secrets(src: &str) -> BTreeSet<String> {
    let v: Value = serde_json::from_str(src).unwrap_or_default();
    let mut out = BTreeSet::new();
    collect(&v, "", &mut out);
    // Bearer/Basic/Token values: also look for the bare token after the scheme.
    let extra: Vec<String> =
        out.iter().filter_map(|s| s.split_once(' ').map(|(_, t)| t.trim().to_string())).filter(|t| t.len() >= 8).collect();
    out.extend(extra);
    out
}

pub fn scan(src: &str, files: &BTreeMap<String, String>) -> Check {
    let secrets = source_secrets(src);
    let mut leaks = vec![];
    for (path, content) in files {
        for s in &secrets {
            if content.contains(s.as_str()) {
                let shown: String = s.chars().take(4).collect();
                leaks.push(format!("{path}: value starting '{shown}…'"));
            }
        }
    }
    if leaks.is_empty() {
        check(
            "no_secrets",
            CheckStatus::Passed,
            format!("{} credential-like value(s) in the source; none appear in generated files", secrets.len()),
        )
    } else {
        check("no_secrets", CheckStatus::Failed, format!("credentials copied into generated files: {}", leaks.join("; ")))
    }
}
