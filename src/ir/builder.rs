//! Builds IR v1 from the frontend AST. Port arities and operations are resolved here,
//! literal secrets are lifted out into environment-variable references.
use super::schema::*;
use crate::diagnostics::{Diagnostic, Severity};
use crate::frontend::ast::{ExprPart, ParamValue, Workflow, WorkflowNode};
use crate::frontend::catalog;
use crate::frontend::FrontendOutput;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub fn build(fe: &FrontendOutput, source_text: &str) -> IrWorkflow {
    let wf = &fe.workflow;
    let mut diags: Vec<IrDiagnostic> = fe.diagnostics.iter().map(to_ir_diag).collect();
    let mut ids = BTreeSet::new();
    let id_of: BTreeMap<&str, String> = wf.nodes.iter().map(|n| (n.name.as_str(), unique_slug(&n.name, &mut ids))).collect();

    let mut credentials: BTreeMap<String, IrCredential> = BTreeMap::new();
    let mut secrets = Vec::new();
    let mut nodes = Vec::new();
    for n in &wf.nodes {
        let id = id_of[n.name.as_str()].clone();
        let (kind, op) = classify(n);
        if kind == NodeKind::Unsupported {
            // Already reported by the frontend as W020; record the IR consequence.
            diags.push(diag(
                Severity::Warning,
                "IR100",
                "node has no IR operation; it will be emitted as an explicit unsupported stub",
                Some(&n.name),
                None,
            ));
        }
        let params = n
            .parameters
            .iter()
            .map(|p| IrParam { name: p.name.clone(), value: lower(&p.value, &id, &n.name, &p.name, &mut secrets, &mut diags) })
            .collect();
        let mut cred_keys = Vec::new();
        for c in &n.credentials {
            let key = format!("CRED_{}_{}", env_part(&c.cred_type), env_part(&c.name));
            credentials
                .entry(key.clone())
                .or_insert_with(|| IrCredential { key: key.clone(), cred_type: c.cred_type.clone(), name: c.name.clone(), used_by: vec![] })
                .used_by
                .push(id.clone());
            cred_keys.push(key);
        }
        let used_out =
            wf.connections.iter().filter(|c| c.source == n.name && c.kind == "main").map(|c| c.source_output + 1).max().unwrap_or(0);
        let used_in =
            wf.connections.iter().filter(|c| c.target == n.name && c.kind == "main").map(|c| c.target_input + 1).max().unwrap_or(0);
        for p in ["numberInputs", "numberOutputs"] {
            if port_count(n, p).is_some_and(|x| !x.1) {
                diags.push(diag(
                    Severity::Warning,
                    "IR104",
                    &format!("{p} must be a number from 1 to {MAX_PORTS}; using {MAX_PORTS}"),
                    Some(&n.name),
                    Some(p),
                ));
            }
        }
        let mut outputs = output_labels(n);
        if n.on_error == crate::frontend::ast::OnError::ContinueErrorOutput {
            outputs.push("error".into());
        }
        if used_out > outputs.len() {
            if kind != NodeKind::Unsupported {
                diags.push(diag(
                    Severity::Warning,
                    "IR101",
                    &format!("connection uses output {} but node declares {}", used_out - 1, outputs.len()),
                    Some(&n.name),
                    None,
                ));
            }
            while outputs.len() < used_out {
                outputs.push(format!("output_{}", outputs.len()));
            }
        }
        let mut inputs = input_count(n, kind);
        if used_in > inputs && kind != NodeKind::Trigger {
            if kind != NodeKind::Unsupported {
                diags.push(diag(
                    Severity::Warning,
                    "IR102",
                    &format!("connection uses input {} but node declares {}", used_in - 1, inputs),
                    Some(&n.name),
                    None,
                ));
            }
            inputs = used_in;
        }
        nodes.push(IrNode {
            id,
            name: n.name.clone(),
            kind,
            op,
            source: IrSource { n8n_type: n.node_type.clone(), type_version: n.type_version, n8n_id: n.id.clone(), position: n.position },
            params,
            inputs,
            outputs,
            error_policy: n.on_error,
            retry: IrRetry { enabled: n.retry.enabled, max_tries: n.retry.max_tries, wait_ms: n.retry.wait_ms },
            flags: IrFlags { disabled: n.disabled, always_output_data: n.always_output_data, execute_once: n.execute_once },
            credentials: cred_keys,
            notes: n.notes.as_ref().map(|t| {
                if contains_secret_text(t) {
                    diags.push(diag(Severity::Warning, "IR111", "credential-like text removed from node notes", Some(&n.name), None));
                    "[redacted: contained credential-like text]".to_string()
                } else {
                    t.clone()
                }
            }),
        });
    }
    let mut pin_data = pin_by_id(wf, &id_of);
    for (node, items) in pin_data.iter_mut() {
        let redacted: usize = items.iter_mut().map(redact_json).sum();
        if redacted > 0 {
            diags.push(diag(
                Severity::Warning,
                "IR111",
                &format!("{redacted} credential-like value(s) redacted from pinned data"),
                Some(node),
                None,
            ));
        }
    }
    let mut edges: Vec<IrEdge> = wf
        .connections
        .iter()
        .filter(|c| c.kind == "main")
        .filter_map(|c| {
            Some(IrEdge {
                src: id_of.get(c.source.as_str())?.clone(),
                src_output: c.source_output,
                dst: id_of.get(c.target.as_str())?.clone(),
                dst_input: c.target_input,
            })
        })
        .collect();
    edges.sort();
    edges.dedup();
    let mut attachments: Vec<IrAttachment> = vec![];
    for c in wf.connections.iter().filter(|c| c.kind.starts_with("ai_")) {
        if let (Some(src), Some(dst)) = (id_of.get(c.source.as_str()), id_of.get(c.target.as_str())) {
            attachments.push(IrAttachment { kind: c.kind.clone(), src: src.clone(), dst: dst.clone(), index: c.target_input });
        }
    }
    attachments.sort();
    attachments.dedup();
    for c in wf.connections.iter().filter(|c| c.kind != "main" && !c.kind.starts_with("ai_")) {
        diags.push(diag(
            Severity::Warning,
            "IR103",
            &format!("'{}' sub-connection to '{}' is not modelled", c.kind, c.target),
            Some(&c.source),
            None,
        ));
    }
    IrWorkflow {
        ir_version: crate::IR_VERSION.into(),
        meta: IrMeta {
            name: wf.name.clone(),
            n8n_id: wf.id.clone(),
            source_hash: format!("{:016x}", fnv1a(source_text.as_bytes())),
            compiler_version: crate::VERSION.into(),
            active: wf.active,
        },
        settings: IrSettings {
            execution_order: wf.settings.execution_order,
            timezone: wf.settings.timezone.clone(),
            error_workflow: wf.settings.error_workflow.clone(),
            execution_timeout_s: wf.settings.execution_timeout_s,
        },
        triggers: wf.triggers.iter().map(|t| IrTrigger { node: id_of[t.node.as_str()].clone(), kind: t.kind }).collect(),
        nodes,
        edges,
        credentials: credentials.into_values().collect(),
        secrets,
        pin_data,
        diagnostics: diags,
        attachments,
        shared_exprs: vec![],
        optimizations: vec![],
        requirements: vec![],
    }
}

fn pin_by_id(wf: &Workflow, id_of: &BTreeMap<&str, String>) -> BTreeMap<String, Vec<Value>> {
    wf.pin_data.iter().filter_map(|(k, v)| Some((id_of.get(k.as_str())?.clone(), v.clone()))).collect()
}

fn to_ir_diag(d: &Diagnostic) -> IrDiagnostic {
    IrDiagnostic { severity: d.severity, code: d.code.into(), message: d.message.clone(), node: d.node.clone(), param: d.param.clone() }
}

fn diag(severity: Severity, code: &str, msg: &str, node: Option<&str>, param: Option<&str>) -> IrDiagnostic {
    IrDiagnostic { severity, code: code.into(), message: msg.into(), node: node.map(Into::into), param: param.map(Into::into) }
}

pub fn fnv1a(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf29ce484222325u64, |h, x| (h ^ *x as u64).wrapping_mul(0x100000001b3))
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let t = out.trim_matches('_').to_string();
    match t.chars().next() {
        None => "node".into(),
        Some(c) if c.is_ascii_digit() => format!("n_{t}"),
        _ => t,
    }
}

fn unique_slug(name: &str, used: &mut BTreeSet<String>) -> String {
    let base = slug(name);
    let mut s = base.clone();
    let mut i = 2;
    while !used.insert(s.clone()) {
        s = format!("{base}_{i}");
        i += 1;
    }
    s
}

fn env_part(s: &str) -> String {
    slug(s).to_ascii_uppercase()
}

/// Operation table: n8n short type → (kind, op).
pub fn op_for(short: &str) -> Option<(NodeKind, &'static str)> {
    use NodeKind::*;
    Some(match short {
        "manualTrigger" | "start" => (Trigger, "trigger.manual"),
        "webhook" => (Trigger, "trigger.webhook"),
        "scheduleTrigger" => (Trigger, "trigger.schedule"),
        "httpRequest" => (Action, "http.request"),
        "if" => (Condition, "flow.if"),
        "switch" => (Condition, "flow.switch"),
        "filter" => (Condition, "flow.filter"),
        "set" => (Transform, "data.set"),
        "code" => (Transform, "data.code"),
        "splitOut" => (Transform, "data.split_out"),
        "aggregate" => (Transform, "data.aggregate"),
        "limit" => (Transform, "data.limit"),
        "sort" => (Transform, "data.sort"),
        "removeDuplicates" => (Transform, "data.remove_duplicates"),
        "summarize" => (Transform, "data.summarize"),
        "extractFromFile" => (Transform, "file.extract"),
        "convertToFile" => (Transform, "file.convert"),
        "html" => (Transform, "data.html"),
        "merge" => (Flow, "flow.merge"),
        "splitInBatches" => (Flow, "flow.loop"),
        "wait" => (Flow, "flow.wait"),
        "noOp" => (Flow, "flow.noop"),
        "stopAndError" => (Flow, "flow.stop_and_error"),
        "respondToWebhook" => (Action, "flow.respond_to_webhook"),
        "postgres" => (Integration, "integration.postgres"),
        "mySql" => (Integration, "integration.mysql"),
        "slack" => (Integration, "integration.slack"),
        "emailSend" => (Integration, "integration.email_send"),
        "googleSheets" => (Integration, "integration.google_sheets"),
        "googleDrive" => (Integration, "integration.google_drive"),
        "gmail" => (Integration, "integration.gmail"),
        "telegram" => (Integration, "integration.telegram"),
        _ => return None,
    })
}

pub const KNOWN_OPS: &[&str] = &[
    "trigger.manual",
    "trigger.webhook",
    "trigger.schedule",
    "http.request",
    "flow.if",
    "flow.switch",
    "flow.filter",
    "data.set",
    "data.code",
    "data.split_out",
    "data.aggregate",
    "data.limit",
    "data.sort",
    "data.remove_duplicates",
    "file.extract",
    "file.convert",
    "data.html",
    "data.summarize",
    "flow.merge",
    "flow.loop",
    "flow.wait",
    "flow.stop_and_error",
    "flow.noop",
    "flow.respond_to_webhook",
    "integration.postgres",
    "integration.mysql",
    "integration.slack",
    "integration.email_send",
    "integration.google_sheets",
    "integration.google_drive",
    "integration.gmail",
    "integration.telegram",
    "trigger.chat",
    "ai.agent",
    "ai.chain_llm",
    "ai.openai",
    "ai.information_extractor",
    "ai.text_classifier",
    "ai.sentiment",
    "ai.model",
    "ai.memory.buffer",
    "ai.parser.structured",
    "ai.parser.item_list",
    "ai.parser.autofixing",
    "ai.tool.calculator",
    "ai.tool.think",
    "ai.tool.wikipedia",
    "unsupported",
];

/// Operation table for `@n8n/n8n-nodes-langchain` nodes.
pub fn ai_op_for(short: &str) -> Option<(NodeKind, &'static str)> {
    use NodeKind::*;
    Some(match short {
        "agent" => (Action, "ai.agent"),
        "chainLlm" => (Action, "ai.chain_llm"),
        "chatTrigger" => (Trigger, "trigger.chat"),
        "openAi" => (Action, "ai.openai"),
        "informationExtractor" => (Action, "ai.information_extractor"),
        "textClassifier" => (Condition, "ai.text_classifier"),
        "sentimentAnalysis" => (Condition, "ai.sentiment"),
        s if s.starts_with("lmChat") => (Sub, "ai.model"),
        "memoryBufferWindow" => (Sub, "ai.memory.buffer"),
        "outputParserStructured" => (Sub, "ai.parser.structured"),
        "outputParserItemList" => (Sub, "ai.parser.item_list"),
        "outputParserAutofixing" => (Sub, "ai.parser.autofixing"),
        "toolCalculator" => (Sub, "ai.tool.calculator"),
        "toolThink" => (Sub, "ai.tool.think"),
        "toolWikipedia" => (Sub, "ai.tool.wikipedia"),
        _ => return None,
    })
}

fn classify(n: &WorkflowNode) -> (NodeKind, String) {
    let known = catalog::lookup(&n.node_type).is_some();
    let is_ai = n.node_type.starts_with(catalog::AI_PACKAGE);
    let op = if is_ai { ai_op_for(n.short_type()) } else { op_for(n.short_type()) };
    match (known, op) {
        (true, Some((k, op))) => (k, op.to_string()),
        _ => (NodeKind::Unsupported, "unsupported".into()),
    }
}

/// Upper bound for configurable port counts (guards against absurd values in hostile input).
pub const MAX_PORTS: usize = 64;

fn port_count(n: &WorkflowNode, name: &str) -> Option<(usize, bool)> {
    match n.param(name)? {
        ParamValue::Num(x) if x.is_finite() && *x >= 1.0 && *x <= MAX_PORTS as f64 => Some((*x as usize, true)),
        ParamValue::Num(_) => Some((MAX_PORTS, false)),
        _ => None,
    }
}

fn input_count(n: &WorkflowNode, kind: NodeKind) -> usize {
    // Unsupported trigger types (e.g. telegramTrigger) still start executions: no inputs.
    if kind == NodeKind::Trigger || kind == NodeKind::Sub || crate::frontend::parser::trigger_kind(&n.node_type).is_some() {
        return 0;
    }
    match n.short_type() {
        "merge" if n.type_version >= 3.0 => port_count(n, "numberInputs").map_or(2, |p| p.0),
        "merge" => 2,
        _ => 1,
    }
}

fn output_labels(n: &WorkflowNode) -> Vec<String> {
    let v = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match n.short_type() {
        "if" => v(&["true", "false"]),
        "splitInBatches" if n.type_version >= 3.0 => v(&["done", "loop"]),
        "filter" => {
            let discard =
                n.param("options").and_then(|o| o.get("allowDiscardedItems")).is_some_and(|b| matches!(b, ParamValue::Bool(true)));
            if discard {
                v(&["kept", "discarded"])
            } else {
                v(&["kept"])
            }
        }
        "switch" => switch_outputs(n),
        // 1.3 always has a second "response" output; from 1.4 only with "Enable Response Output".
        "respondToWebhook"
            if n.type_version == 1.3
                || (n.type_version >= 1.4 && n.param("enableResponseOutput").is_some_and(|b| matches!(b, ParamValue::Bool(true)))) =>
        {
            v(&["main", "response"])
        }
        "textClassifier" if n.node_type.starts_with(catalog::AI_PACKAGE) => classifier_outputs(n),
        "sentimentAnalysis" if n.node_type.starts_with(catalog::AI_PACKAGE) => sentiment_outputs(n),
        _ => v(&["main"]),
    }
}

/// Text Classifier: one output per category, plus "other" when the fallback is `other`.
fn classifier_outputs(n: &WorkflowNode) -> Vec<String> {
    let cats = match n.param("categories").and_then(|c| c.get("categories")) {
        Some(ParamValue::List(xs)) => {
            xs.iter().map(|c| c.get("category").and_then(|x| x.as_str()).unwrap_or("category").to_string()).collect()
        }
        _ => vec![],
    };
    let mut out: Vec<String> = cats;
    if n.param("options").and_then(|o| o.get("fallback")).and_then(|f| f.as_str()) == Some("other") {
        out.push("other".into());
    }
    if out.is_empty() {
        out.push("main".into());
    }
    out.truncate(MAX_PORTS);
    out
}

/// Sentiment Analysis: one output per category (default Positive, Neutral, Negative).
fn sentiment_outputs(n: &WorkflowNode) -> Vec<String> {
    let s = n.param("options").and_then(|o| o.get("categories")).and_then(|c| c.as_str()).unwrap_or("Positive, Neutral, Negative");
    let mut out: Vec<String> = s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
    out.truncate(MAX_PORTS);
    if out.is_empty() {
        out.push("main".into());
    }
    out
}

fn switch_outputs(n: &WorkflowNode) -> Vec<String> {
    if n.param("mode").and_then(|m| m.as_str()) == Some("expression") {
        let k = port_count(n, "numberOutputs").map_or(4, |p| p.0);
        return (0..k).map(|i| format!("output_{i}")).collect();
    }
    if n.type_version >= 3.0 {
        let rules = n.param("rules").and_then(|r| r.get("values")).map_or(0, |v| if let ParamValue::List(x) = v { x.len() } else { 0 });
        let mut out: Vec<String> = (0..rules)
            .map(|i| {
                n.param("rules")
                    .and_then(|r| r.get("values"))
                    .and_then(|v| if let ParamValue::List(x) = v { x.get(i) } else { None })
                    .and_then(|r| r.get("outputKey"))
                    .and_then(|k| k.as_str())
                    .map_or_else(|| format!("output_{i}"), String::from)
            })
            .collect();
        let fallback = n.param("options").and_then(|o| o.get("fallbackOutput")).and_then(|f| f.as_str());
        if fallback == Some("extra") {
            out.push("fallback".into());
        }
        if out.is_empty() {
            vec!["output_0".into()]
        } else {
            out
        }
    } else {
        // v1/v2: four fixed outputs.
        (0..4).map(|i| format!("output_{i}")).collect()
    }
}

const SECRET_KEYS: &[&str] =
    &["password", "passwd", "secret", "token", "apikey", "authorization", "privatekey", "clientsecret", "accesskey"];

/// Parameter or header name that conventionally holds a secret (`apiKey`, `X-API-Key`, `client_secret`).
pub fn is_secret_name(name: &str) -> bool {
    let l: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
    SECRET_KEYS.iter().any(|k| l.ends_with(k))
}

/// Literal value that is recognisably a credential regardless of where it appears.
pub fn looks_like_secret_value(s: &str) -> bool {
    let t = s.trim();
    let long = t.len() > 12;
    long && (["Bearer ", "Basic ", "Token "].iter().any(|p| t.starts_with(p))
        || ["sk-", "sk_live_", "ghp_", "github_pat_", "xoxb-", "xoxp-", "AKIA", "AIza"].iter().any(|p| t.starts_with(p)))
}

/// Any recognisable credential inside free text (expression source, notes, pinned data).
pub fn contains_secret_text(s: &str) -> bool {
    const PREFIXES: &[&str] = &["Bearer ", "Basic ", "Token ", "sk-", "sk_live_", "ghp_", "github_pat_", "xoxb-", "xoxp-", "AKIA", "AIza"];
    PREFIXES.iter().any(|p| {
        s.match_indices(p).any(|(i, _)| {
            let tail = &s[i..];
            let end = tail
                .char_indices()
                .skip(p.len())
                .find(|(_, c)| matches!(c, '"' | '\'' | '`' | '}' | '\n' | ',' | ')') || c.is_whitespace())
                .map_or(tail.len(), |x| x.0);
            looks_like_secret_value(&tail[..end])
        })
    })
}

fn expr_has_secret_literal(e: &crate::frontend::ast::WorkflowExpression) -> bool {
    e.parts.iter().any(|p| match p {
        ExprPart::Lit { v } => contains_secret_text(v),
        ExprPart::Code { src, .. } => contains_secret_text(src),
    })
}

fn unique_secret_key(base: String, secrets: &[IrSecret]) -> String {
    let mut k = base.clone();
    let mut i = 2;
    while secrets.iter().any(|s| s.key == k) {
        k = format!("{base}_{i}");
        i += 1;
    }
    k
}

fn lift_secret(node_id: &str, node: &str, path: &str, secrets: &mut Vec<IrSecret>, diags: &mut Vec<IrDiagnostic>) -> IrValue {
    let key = unique_secret_key(format!("SECRET_{}_{}", node_id.to_ascii_uppercase(), env_part(path)), secrets);
    secrets.push(IrSecret { key: key.clone(), node: node_id.into(), param: path.into() });
    diags.push(diag(Severity::Warning, "IR110", &format!("literal secret moved to environment variable {key}"), Some(node), Some(path)));
    IrValue::Secret { key }
}

/// Replace credential-like strings in free-form JSON (pinned data) with a marker.
pub fn redact_json(v: &mut Value) -> usize {
    match v {
        Value::String(s) if contains_secret_text(s) => {
            *s = "***REDACTED***".into();
            1
        }
        Value::Array(a) => a.iter_mut().map(redact_json).sum(),
        Value::Object(m) => m
            .iter_mut()
            .map(|(k, x)| {
                if is_secret_name(k) && matches!(x, Value::String(s) if !s.is_empty()) || is_secret_name(k) && x.is_number() {
                    *x = Value::String("***REDACTED***".into());
                    1
                } else {
                    redact_json(x)
                }
            })
            .sum(),
        _ => 0,
    }
}

/// `{name: "X-API-Key", value: "..."}` pairs (HTTP headers, query params, body fields).
fn pair_name_is_secret(kv: &[(String, ParamValue)]) -> bool {
    kv.iter().any(|(k, v)| k == "name" && v.as_str().is_some_and(is_secret_name))
}

fn lower(v: &ParamValue, node_id: &str, node: &str, path: &str, secrets: &mut Vec<IrSecret>, diags: &mut Vec<IrDiagnostic>) -> IrValue {
    lower_in(v, node_id, node, path, false, secrets, diags)
}

#[allow(clippy::too_many_arguments)]
fn lower_in(
    v: &ParamValue,
    node_id: &str,
    node: &str,
    path: &str,
    secret_slot: bool,
    secrets: &mut Vec<IrSecret>,
    diags: &mut Vec<IrDiagnostic>,
) -> IrValue {
    let last = path.rsplit(['.', '[']).next().unwrap_or(path);
    match v {
        ParamValue::Null => IrValue::Const { v: Value::Null },
        ParamValue::Bool(b) => IrValue::Const { v: json!(b) },
        ParamValue::Num(_) if secret_slot || is_secret_name(last) => lift_secret(node_id, node, path, secrets, diags),
        ParamValue::Num(x) => IrValue::Const { v: num(*x) },
        ParamValue::Str(s) => {
            if !s.is_empty() && (secret_slot || is_secret_name(last) || looks_like_secret_value(s)) {
                lift_secret(node_id, node, path, secrets, diags)
            } else {
                IrValue::Const { v: json!(s) }
            }
        }
        ParamValue::Expr(e) => {
            // A constant expression in a secret slot is a literal secret too; so is any
            // credential-looking literal inside an expression or `=`-text.
            let constant = e.info.dollar_vars.is_empty() && e.info.node_refs.is_empty() && e.error.is_none() && !e.info.has_opaque;
            if (secret_slot || is_secret_name(last)) && constant || expr_has_secret_literal(e) {
                return lift_secret(node_id, node, path, secrets, diags);
            }
            if let Some(err) = &e.error {
                return IrValue::Opaque { src: e.source.clone(), reason: err.clone() };
            }
            if e.info.has_opaque {
                return IrValue::Opaque { src: e.source.clone(), reason: "statement block inside expression".into() };
            }
            if e.single {
                if let ExprPart::Code { ast, .. } = &e.parts[0] {
                    return IrValue::Expr { src: e.source.clone(), expr: ast.clone(), info: e.info.clone() };
                }
            }
            IrValue::Template {
                src: e.source.clone(),
                parts: e
                    .parts
                    .iter()
                    .map(|p| match p {
                        ExprPart::Lit { v } => IrTplPart::Lit { v: v.clone() },
                        ExprPart::Code { ast, .. } => IrTplPart::Expr { expr: ast.clone() },
                    })
                    .collect(),
                info: e.info.clone(),
            }
        }
        ParamValue::List(xs) => IrValue::List {
            items: xs.iter().enumerate().map(|(i, x)| lower(x, node_id, node, &format!("{path}[{i}]"), secrets, diags)).collect(),
        },
        ParamValue::Map(kv) => {
            let pair_secret = pair_name_is_secret(kv);
            IrValue::Map {
                entries: kv
                    .iter()
                    .map(|(k, x)| {
                        let slot = pair_secret && k == "value";
                        IrParam { name: k.clone(), value: lower_in(x, node_id, node, &format!("{path}.{k}"), slot, secrets, diags) }
                    })
                    .collect(),
            }
        }
    }
}

fn num(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 9.0e15 {
        json!(x as i64)
    } else {
        json!(x)
    }
}
