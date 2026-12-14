//! Compile-time checks added with the n8n 2.50.11 node versions.
use n8n2py::backend::{BackendOptions, NodeStatus};
use n8n2py::optimize::OptOptions;
use n8n2py::pipeline::{compile, CompileOptions};
use serde_json::{json, Value};

fn status(node: Value, trigger_first: bool) -> (NodeStatus, Vec<String>) {
    let nodes =
        if trigger_first { json!([{"name": "T", "type": "n8n-nodes-base.manualTrigger", "typeVersion": 1}, node]) } else { json!([node]) };
    let name = nodes.as_array().unwrap().last().unwrap()["name"].as_str().unwrap().to_string();
    let conns = if trigger_first { json!({"T": {"main": [[{"node": name, "type": "main", "index": 0}]]}}) } else { json!({}) };
    let src = json!({"nodes": nodes, "connections": conns}).to_string();
    let opts = CompileOptions { opt: OptOptions::default(), backend: BackendOptions::default(), validate: false, max_repairs: 0 };
    let g = compile(&src, &opts).unwrap().1;
    let n = g.nodes.into_iter().find(|n| n.id == name.to_lowercase()).unwrap();
    (n.status, n.problems)
}

#[test]
fn webhook_and_chat_authentication_are_refused() {
    let (s, p) = status(
        json!({"name": "W", "type": "n8n-nodes-base.webhook", "typeVersion": 2.3,
        "parameters": {"path": "x", "authentication": "headerAuth"}}),
        false,
    );
    assert_eq!(s, NodeStatus::Unsupported);
    assert!(p[0].contains("Webhook authentication 'headerAuth'"), "{p:?}");
    let (s, _) = status(
        json!({"name": "C", "type": "@n8n/n8n-nodes-langchain.chatTrigger", "typeVersion": 1.5,
        "parameters": {"authentication": "basicAuth"}}),
        false,
    );
    assert_eq!(s, NodeStatus::Unsupported);
    let (s, _) = status(json!({"name": "W", "type": "n8n-nodes-base.webhook", "typeVersion": 2.3, "parameters": {"path": "x"}}), false);
    assert_eq!(s, NodeStatus::Converted);
}

#[test]
fn schedule_13_rejects_invalid_intervals_and_14_misfire_settings() {
    let rule = |v| json!({"interval": [{"field": "hours", "hoursInterval": v}]});
    let (s, p) =
        status(json!({"name": "S", "type": "n8n-nodes-base.scheduleTrigger", "typeVersion": 1.3, "parameters": {"rule": rule(30)}}), false);
    assert_eq!(s, NodeStatus::Unsupported);
    assert!(p[0].contains("Hours must be in range 1-23"), "{p:?}");
    let (s, _) =
        status(json!({"name": "S", "type": "n8n-nodes-base.scheduleTrigger", "typeVersion": 1.2, "parameters": {"rule": rule(30)}}), false);
    assert_eq!(s, NodeStatus::Converted, "1.2 does not validate intervals");
    let (s, _) = status(
        json!({"name": "S", "type": "n8n-nodes-base.scheduleTrigger", "typeVersion": 1.4,
        "parameters": {"rule": rule(2), "misfirePolicy": "coalesce"}}),
        false,
    );
    assert_eq!(s, NodeStatus::Unsupported);
}

#[test]
fn http_45_continue_on_error_is_refused() {
    let h = |v: f64, on_error: Option<&str>| {
        let mut n = json!({"name": "H", "type": "n8n-nodes-base.httpRequest", "typeVersion": v, "parameters": {"url": "https://x.test"}});
        if let Some(e) = on_error {
            n["onError"] = json!(e);
        }
        status(n, true).0
    };
    assert_eq!(h(4.5, None), NodeStatus::Converted);
    assert_eq!(h(4.4, Some("continueRegularOutput")), NodeStatus::Converted);
    assert_eq!(h(4.5, Some("continueRegularOutput")), NodeStatus::Unsupported);
}

#[test]
fn openai_node_operation_depends_on_version() {
    let o = |v: f64, op: &str| {
        status(
            json!({"name": "O", "type": "@n8n/n8n-nodes-langchain.openAi", "typeVersion": v,
            "parameters": {"resource": "text", "operation": op}, "credentials": {"openAiApi": {"id": "1", "name": "k"}}}),
            true,
        )
        .0
    };
    assert_eq!(o(1.8, "message"), NodeStatus::Converted);
    assert_eq!(o(2.3, "response"), NodeStatus::Converted);
    assert_eq!(o(2.3, "message"), NodeStatus::Unsupported);
}
