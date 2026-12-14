//! Regression tests for defects found in the 2026-12-14 independent review.
use n8n2py::analysis;
use n8n2py::ir::{self, serialize, IrValue};
use n8n2py::optimize::{optimize, OptOptions};
use serde_json::json;

fn two_nodes(params: serde_json::Value) -> String {
    json!({"nodes": [
        {"name": "T", "type": "n8n-nodes-base.manualTrigger", "typeVersion": 1},
        {"name": "S", "type": "n8n-nodes-base.httpRequest", "typeVersion": 4.2, "parameters": params}],
        "connections": {"T": {"main": [[{"node": "S", "type": "main", "index": 0}]]}}})
    .to_string()
}

#[test]
fn secrets_in_expressions_numbers_notes_and_pin_data_never_reach_ir() {
    let s = two_nodes(json!({
        "apiKey": "={{ \"sk-abcdefghijklmnop\" }}",
        "auth": "=Bearer abcdefghijklmnopq",
        "password": 12345678,
        "headers": {"x": "={{ 'Basic ' + 'dXNlcjpwYXNzd29yZDEyMw==' }}"},
        "dynamic": "={{ $json.token }}"
    }))
    .replace("\"typeVersion\":4.2", "\"typeVersion\":4.2,\"notes\":\"key is ghp_abcdefghijklmnopqrstu\"")
    .replace(
        "\"connections\"",
        "\"pinData\":{\"T\":[{\"json\":{\"token\":\"plaintoken999\",\"h\":\"Bearer zzzzzzzzzzzzzz\"}}]},\"connections\"",
    );
    let (ir, v) = ir::compile_to_ir(&s).unwrap();
    assert!(v.is_empty(), "{v:?}");
    let j = serialize::to_json(&ir);
    for leaked in ["abcdefghijklmnop", "abcdefghijklmnopq", "12345678", "ghp_abc", "plaintoken999", "zzzzzzzzzzzzzz"] {
        assert!(!j.contains(leaked), "{leaked} leaked");
    }
    assert!(matches!(ir.node("s").unwrap().param("dynamic"), Some(IrValue::Expr { .. })), "dynamic refs are not secrets");
    let keys: std::collections::BTreeSet<_> = ir.secrets.iter().map(|s| &s.key).collect();
    assert_eq!(keys.len(), ir.secrets.len(), "secret keys unique");
}

#[test]
fn colliding_secret_paths_get_distinct_keys() {
    let (ir, _) = ir::compile_to_ir(&two_nodes(json!({"h": {"apiKey": "aaaaaaaa1"}, "h_apiKey": "bbbbbbbb2"}))).unwrap();
    let keys: Vec<_> = ir.secrets.iter().map(|s| s.key.clone()).collect();
    assert_eq!(keys.len(), 2);
    assert_ne!(keys[0], keys[1]);
}

fn if_node(options: serde_json::Value, node_options: serde_json::Value) -> String {
    json!({"nodes": [
        {"name": "T", "type": "n8n-nodes-base.manualTrigger", "typeVersion": 1},
        {"name": "If", "type": "n8n-nodes-base.if", "typeVersion": 2, "parameters": {
            "conditions": {"options": options, "conditions": [{"leftValue": "ABC", "rightValue": "abc",
                "operator": {"type": "string", "operation": "equals"}}], "combinator": "and"},
            "options": node_options}},
        {"name": "Yes", "type": "n8n-nodes-base.set", "typeVersion": 3.4},
        {"name": "No", "type": "n8n-nodes-base.set", "typeVersion": 3.4}],
     "connections": {"T": {"main": [[{"node": "If", "type": "main", "index": 0}]]},
                     "If": {"main": [[{"node": "Yes", "type": "main", "index": 0}], [{"node": "No", "type": "main", "index": 0}]]}}})
    .to_string()
}

#[test]
fn if_with_expression_options_is_not_folded() {
    // Shape of real n8n IF v2 exports.
    let s =
        if_node(json!({"caseSensitive": "={{!$parameter.options.ignoreCase}}", "typeValidation": "strict"}), json!({"ignoreCase": true}));
    let (mut ir, _) = ir::compile_to_ir(&s).unwrap();
    assert!(analysis::run(&ir).flow.statically_unreachable.is_empty());
    optimize(&mut ir, &OptOptions::on());
    assert!(ir.node("if").is_some() && ir.node("yes").is_some() && ir.node("no").is_some());
    // Literal options are still folded.
    let (mut ir, _) = ir::compile_to_ir(&if_node(json!({"caseSensitive": true}), json!({}))).unwrap();
    optimize(&mut ir, &OptOptions::on());
    assert!(ir.node("if").is_none() && ir.node("yes").is_none());
    // Loose type validation as an expression: not folded, no T001 noise.
    let s = if_node(json!({"typeValidation": "={{ $parameter.looseTypeValidation ? 'loose' : 'strict' }}"}), json!({}));
    let (mut ir, _) = ir::compile_to_ir(&s).unwrap();
    optimize(&mut ir, &OptOptions::on());
    assert!(ir.node("if").is_some());
}

#[test]
fn escapes_fold_to_correct_constant() {
    let s = two_nodes(json!({"v": "={{ \"\\u0041\\x41\" + `\\t${1}` }}"}));
    let (mut ir, _) = ir::compile_to_ir(&s).unwrap();
    optimize(&mut ir, &OptOptions::on());
    assert_eq!(ir.node("s").unwrap().param("v"), Some(&IrValue::Const { v: json!("AA\t1") }));
}

#[test]
fn invalid_js_is_opaque_not_folded() {
    for e in ["={{ -2 ** 2 }}", "={{ 1 || 2 ?? 3 }}"] {
        let (mut ir, _) = ir::compile_to_ir(&two_nodes(json!({ "v": e }))).unwrap();
        optimize(&mut ir, &OptOptions::on());
        assert!(matches!(ir.node("s").unwrap().param("v"), Some(IrValue::Opaque { .. })), "{e}");
    }
}

#[test]
fn hostile_port_counts_are_capped() {
    let s = json!({"nodes": [
        {"name": "T", "type": "n8n-nodes-base.manualTrigger", "typeVersion": 1},
        {"name": "Sw", "type": "n8n-nodes-base.switch", "typeVersion": 3.2, "parameters": {"mode": "expression", "numberOutputs": 1e12}},
        {"name": "M", "type": "n8n-nodes-base.merge", "typeVersion": 3, "parameters": {"numberInputs": -5}}],
        "connections": {"T": {"main": [[{"node": "Sw", "type": "main", "index": 0}]]}}})
    .to_string();
    let (ir, v) = ir::compile_to_ir(&s).unwrap();
    assert!(v.is_empty());
    assert_eq!(ir.node("sw").unwrap().outputs.len(), n8n2py::ir::builder::MAX_PORTS);
    assert!(ir.diagnostics.iter().filter(|d| d.code == "IR104").count() == 2);
}

#[test]
fn ai_subconnections_without_type_are_not_main_edges() {
    let s = json!({"nodes": [
        {"name": "T", "type": "n8n-nodes-base.manualTrigger", "typeVersion": 1},
        {"name": "Tool", "type": "@n8n/n8n-nodes-langchain.toolCode", "typeVersion": 1},
        {"name": "Agent", "type": "@n8n/n8n-nodes-langchain.agent", "typeVersion": 1}],
        "connections": {"Tool": {"ai_tool": [[{"node": "Agent", "index": 0}]]}}})
    .to_string();
    let (ir, _) = ir::compile_to_ir(&s).unwrap();
    assert!(ir.edges.is_empty());
    // Since IR 1.3 AI sub-connections are kept as attachments (sub-node configures its parent).
    assert_eq!(ir.attachments.len(), 1);
    assert_eq!(
        (ir.attachments[0].kind.as_str(), ir.attachments[0].src.as_str(), ir.attachments[0].dst.as_str()),
        ("ai_tool", "tool", "agent")
    );
}

#[test]
fn unsupported_triggers_are_never_bypassed() {
    let s = json!({"nodes": [
        {"name": "Tg", "type": "n8n-nodes-base.telegramTrigger", "typeVersion": 1, "disabled": true},
        {"name": "X", "type": "n8n-nodes-base.set", "typeVersion": 3.4}],
        "connections": {"Tg": {"main": [[{"node": "X", "type": "main", "index": 0}]]}}})
    .to_string();
    let (mut ir, v) = ir::compile_to_ir(&s).unwrap();
    assert!(v.is_empty(), "{v:?}");
    assert_eq!(ir.node("tg").unwrap().inputs, 0);
    optimize(&mut ir, &OptOptions::on());
    assert!(ir.node("tg").is_some());
}
