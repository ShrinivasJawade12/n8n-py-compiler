//! A2: lowers the raw serde export into the normalized [`Workflow`] tree, parsing
//! every expression parameter on the way.
use super::ast::*;
use super::expr_lexer::{split_template, Segment};
use super::expr_parser::{analyze, parse_expr, Expr, ExprInfo, TplPart};
use super::raw::{parse_raw, RawNode, RawWorkflow};
use crate::diagnostics::{Diagnostic, Severity};
use serde_json::Value;

#[derive(Debug, thiserror::Error)]
pub enum ParseFailure {
    #[error("invalid workflow JSON: {0}")]
    Json(#[from] serde_json::Error),
}

pub fn parse_workflow(src: &str, diags: &mut Vec<Diagnostic>) -> Result<Workflow, ParseFailure> {
    let raw = parse_raw(src)?;
    Ok(lower(raw, diags))
}

fn lower(raw: RawWorkflow, diags: &mut Vec<Diagnostic>) -> Workflow {
    let nodes: Vec<WorkflowNode> = raw.nodes.into_iter().enumerate().map(|(i, n)| lower_node(i, n, diags)).collect();
    let mut connections = Vec::new();
    for (source, kinds) in raw.connections {
        for (kind, outputs) in kinds {
            for (out_idx, targets) in outputs.into_iter().enumerate() {
                for t in targets.unwrap_or_default() {
                    connections.push(WorkflowConnection {
                        source: source.clone(),
                        source_output: out_idx,
                        target: t.node,
                        target_input: t.index,
                        // The outer key is authoritative; a target's own `type` defaults to "main".
                        kind: kind.clone(),
                    });
                }
            }
        }
    }
    let triggers =
        nodes.iter().filter_map(|n| trigger_kind(&n.node_type).map(|kind| WorkflowTrigger { node: n.name.clone(), kind })).collect();
    Workflow {
        id: raw.id.map(|v| match v {
            Value::String(s) => s,
            o => o.to_string(),
        }),
        name: raw.name.unwrap_or_else(|| "workflow".into()),
        nodes,
        connections,
        settings: lower_settings(raw.settings),
        triggers,
        pin_data: raw.pin_data.unwrap_or_default(),
        active: raw.active.unwrap_or(false),
    }
}

pub fn trigger_kind(node_type: &str) -> Option<TriggerKind> {
    let short = node_type.rsplit('.').next().unwrap_or(node_type);
    Some(match short {
        "manualTrigger" | "start" => TriggerKind::Manual,
        "webhook" => TriggerKind::Webhook,
        "scheduleTrigger" | "cron" | "interval" => TriggerKind::Schedule,
        "formTrigger" => TriggerKind::Form,
        "errorTrigger" => TriggerKind::ErrorTrigger,
        "executeWorkflowTrigger" => TriggerKind::ExecuteWorkflow,
        "chatTrigger" => TriggerKind::Chat,
        s if s.ends_with("Trigger") => TriggerKind::Other,
        _ => return None,
    })
}

fn lower_settings(v: Option<Value>) -> WorkflowSettings {
    let mut extra: std::collections::BTreeMap<String, Value> = match v {
        Some(Value::Object(m)) => m.into_iter().collect(),
        _ => Default::default(),
    };
    let s = |extra: &mut std::collections::BTreeMap<String, Value>, k: &str| extra.remove(k).and_then(|v| v.as_str().map(String::from));
    let execution_order = match s(&mut extra, "executionOrder").as_deref() {
        Some("v1") => ExecutionOrder::V1,
        _ => ExecutionOrder::Legacy,
    };
    WorkflowSettings {
        execution_order,
        timezone: s(&mut extra, "timezone"),
        error_workflow: s(&mut extra, "errorWorkflow"),
        execution_timeout_s: extra.remove("executionTimeout").and_then(|v| v.as_i64()).filter(|t| *t > 0),
        extra,
    }
}

fn lower_node(i: usize, n: RawNode, diags: &mut Vec<Diagnostic>) -> WorkflowNode {
    let name = n.name.clone();
    let mut parameters = Vec::new();
    if let Some(Value::Object(m)) = n.parameters {
        for (k, v) in m {
            let value = lower_value(&v, &name, &k, diags);
            parameters.push(WorkflowParameter { name: k, value });
        }
    }
    html_template_resolvables(&n.node_type, &mut parameters, &name, diags);
    let credentials = n
        .credentials
        .unwrap_or_default()
        .into_iter()
        .map(|(cred_type, v)| CredentialRef {
            cred_type,
            id: v.get("id").and_then(|x| x.as_str()).map(String::from),
            name: v.get("name").and_then(|x| x.as_str()).map(String::from).unwrap_or_default(),
        })
        .collect();
    let on_error = match n.on_error.as_deref() {
        Some("continueRegularOutput") => OnError::ContinueRegularOutput,
        Some("continueErrorOutput") => OnError::ContinueErrorOutput,
        Some(_) => OnError::StopWorkflow,
        None if n.continue_on_fail == Some(true) => OnError::ContinueRegularOutput,
        None => OnError::StopWorkflow,
    };
    let pos = n.position.unwrap_or_default();
    WorkflowNode {
        id: n.id.unwrap_or_else(|| format!("node-{i}")),
        name: n.name,
        node_type: n.node_type,
        type_version: n.type_version,
        position: (pos.first().copied().unwrap_or(0.0), pos.get(1).copied().unwrap_or(0.0)),
        parameters,
        credentials,
        disabled: n.disabled.unwrap_or(false),
        on_error,
        retry: RetryPolicy {
            enabled: n.retry_on_fail.unwrap_or(false),
            // n8n defaults: 3 tries, 1000 ms.
            max_tries: n.max_tries.unwrap_or(3),
            wait_ms: n.wait_between_tries.unwrap_or(1000),
        },
        always_output_data: n.always_output_data.unwrap_or(false),
        execute_once: n.execute_once.unwrap_or(false),
        notes: n.notes,
        webhook_id: n.webhook_id,
    }
}

/// The HTML node's "Generate HTML template" resolves `{{ … }}` placeholders itself, in a plain
/// (not `=`-prefixed) string, as `String(value)` (n8n `resolveExpressions`). Each placeholder is
/// added as an expression in the synthetic parameter `__resolvables`, in order; the runtime puts
/// the values back into the raw text.
fn html_template_resolvables(node_type: &str, params: &mut Vec<WorkflowParameter>, node: &str, diags: &mut Vec<Diagnostic>) {
    if node_type != "n8n-nodes-base.html" {
        return;
    }
    let op = params.iter().find(|p| p.name == "operation").map(|p| &p.value);
    if !matches!(op, None | Some(ParamValue::Str(_))) {
        return;
    }
    if let Some(ParamValue::Str(o)) = op {
        if o != "generateHtmlTemplate" {
            return;
        }
    }
    let Some(ParamValue::Str(html)) = params.iter().find(|p| p.name == "html").map(|p| &p.value) else { return };
    let mut found = Vec::new();
    let mut rest = html.as_str();
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else { break };
        found.push(rest[start..start + 2 + end + 2].to_string());
        rest = &after[end + 2..];
    }
    if found.is_empty() {
        return;
    }
    let list = found
        .iter()
        .enumerate()
        .map(|(i, r)| lower_value(&Value::String(format!("={r}")), node, &format!("html{{{{{i}}}}}"), diags))
        .collect();
    let texts = found.into_iter().map(ParamValue::Str).collect();
    params.push(WorkflowParameter { name: "__resolvables".into(), value: ParamValue::List(list) });
    params.push(WorkflowParameter { name: "__resolvable_texts".into(), value: ParamValue::List(texts) });
}

fn lower_value(v: &Value, node: &str, path: &str, diags: &mut Vec<Diagnostic>) -> ParamValue {
    match v {
        Value::Null => ParamValue::Null,
        Value::Bool(b) => ParamValue::Bool(*b),
        Value::Number(n) => ParamValue::Num(n.as_f64().unwrap_or(0.0)),
        Value::String(s) => match s.strip_prefix('=') {
            Some(body) => {
                let e = parse_template(s, body);
                if let Some(err) = &e.error {
                    diags.push(
                        Diagnostic::new(Severity::Warning, "W030", format!("expression not in supported subset: {err}"))
                            .node(node)
                            .param(path),
                    );
                }
                ParamValue::Expr(Box::new(e))
            }
            None => ParamValue::Str(s.clone()),
        },
        Value::Array(a) => {
            ParamValue::List(a.iter().enumerate().map(|(i, x)| lower_value(x, node, &format!("{path}[{i}]"), diags)).collect())
        }
        Value::Object(m) => {
            ParamValue::Map(m.iter().map(|(k, x)| (k.clone(), lower_value(x, node, &format!("{path}.{k}"), diags))).collect())
        }
    }
}

/// Parse an `=`-prefixed parameter. Never fails: unsupported code becomes `Expr::Opaque`.
pub fn parse_template(source: &str, body: &str) -> WorkflowExpression {
    let mut error = None;
    let segments = match split_template(body) {
        Ok(s) => s,
        Err(e) => {
            error = Some(format!("{} at {}", e.message, e.pos));
            vec![Segment::Code { src: body.to_string(), offset: 0 }]
        }
    };
    let mut parts = Vec::new();
    let mut info = ExprInfo::default();
    for seg in segments {
        match seg {
            Segment::Literal(v) => parts.push(ExprPart::Lit { v }),
            Segment::Code { src, .. } => {
                let ast = if error.is_some() {
                    Expr::Opaque { src: src.clone() }
                } else {
                    match parse_expr(&src) {
                        Ok(a) => a,
                        Err(e) => {
                            error = Some(format!("{} in `{}`", e.message, src.trim()));
                            Expr::Opaque { src: src.clone() }
                        }
                    }
                };
                merge_info(&mut info, analyze(&ast));
                parts.push(ExprPart::Code { src, ast });
            }
        }
    }
    let single = parts.len() == 1 && matches!(parts[0], ExprPart::Code { .. });
    WorkflowExpression { source: source.to_string(), parts, single, info, error }
}

fn merge_info(a: &mut ExprInfo, b: ExprInfo) {
    a.node_refs.extend(b.node_refs);
    a.json_paths.extend(b.json_paths);
    a.env_vars.extend(b.env_vars);
    a.dollar_vars.extend(b.dollar_vars);
    a.uses_item |= b.uses_item;
    a.impure |= b.impure;
    a.has_opaque |= b.has_opaque;
}

/// Convenience used in tests and later passes.
pub fn template_to_expr(e: &WorkflowExpression) -> Expr {
    if e.single {
        if let ExprPart::Code { ast, .. } = &e.parts[0] {
            return ast.clone();
        }
    }
    Expr::Template {
        parts: e
            .parts
            .iter()
            .map(|p| match p {
                ExprPart::Lit { v } => TplPart::Str { v: v.clone() },
                ExprPart::Code { ast, .. } => TplPart::Expr { e: ast.clone() },
            })
            .collect(),
    }
}
