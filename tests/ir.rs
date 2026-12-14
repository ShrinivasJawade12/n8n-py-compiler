use n8n2py::ir::{self, builder, migrations, serialize, validator, IrValue, NodeKind};

fn src(name: &str) -> String {
    std::fs::read_to_string(format!("{}/tests/fixtures/workflows/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn build(name: &str) -> ir::IrWorkflow {
    let (ir, v) = ir::compile_to_ir(&src(name)).unwrap();
    assert!(v.is_empty(), "{name}: {v:?}");
    ir
}

const ALL: &[&str] =
    &["01_manual_set.json", "02_webhook_if.json", "03_schedule_http_switch.json", "04_loop_code_merge.json", "05_unsupported_node.json"];

#[test]
fn all_fixtures_build_valid_ir_and_round_trip() {
    for f in ALL {
        let ir = build(f);
        let a = serialize::to_json(&ir);
        let back = serialize::from_json(&a).unwrap_or_else(|e| panic!("{f}: {e}"));
        assert_eq!(back, ir, "{f}");
        assert_eq!(serialize::to_json(&back), a, "{f}: serialization not stable");
    }
}

#[test]
fn deterministic_build() {
    let s = src("04_loop_code_merge.json");
    let a = serialize::to_json(&ir::compile_to_ir(&s).unwrap().0);
    let b = serialize::to_json(&ir::compile_to_ir(&s).unwrap().0);
    assert_eq!(a, b);
}

#[test]
fn ops_ids_and_ports() {
    let ir = build("03_schedule_http_switch.json");
    let sw = ir.node_by_name("By Status").unwrap();
    assert_eq!(sw.op, "flow.switch");
    assert_eq!(sw.id, "by_status");
    assert_eq!(sw.outputs, vec!["paid", "refunded", "fallback"]);
    let http = ir.node_by_name("Get Orders").unwrap();
    assert_eq!((http.kind, http.op.as_str()), (NodeKind::Action, "http.request"));
    assert!(matches!(http.param("url"), Some(IrValue::Template { .. })));
    assert_eq!(http.credentials, vec!["CRED_HTTPHEADERAUTH_ORDERS_API"]);
    assert_eq!(ir.credentials[0].used_by, vec!["get_orders"]);
    let trig = ir.node(&ir.triggers[0].node).unwrap();
    assert_eq!(trig.inputs, 0);

    let ir = build("02_webhook_if.json");
    assert_eq!(ir.node("is_vip").unwrap().outputs, vec!["true", "false"]);
    assert!(ir.pin_data.contains_key("webhook"));
    let cond = ir.node("is_vip").unwrap().param("conditions").unwrap();
    let left = cond
        .get("conditions")
        .and_then(|c| if let IrValue::List { items } = c { items.first() } else { None })
        .and_then(|c| c.get("leftValue"));
    assert!(matches!(left, Some(IrValue::Expr { .. })), "single expression keeps its type");

    let ir = build("04_loop_code_merge.json");
    assert_eq!(ir.node("loop_over_items").unwrap().outputs, vec!["done", "loop"]);
    assert_eq!(ir.node("merge").unwrap().inputs, 2);
}

#[test]
fn unsupported_node_is_explicit() {
    let ir = build("05_unsupported_node.json");
    let n = ir.node("some_vendor").unwrap();
    assert_eq!((n.kind, n.op.as_str()), (NodeKind::Unsupported, "unsupported"));
    assert!(ir.diagnostics.iter().any(|d| d.code == "IR100"));
}

#[test]
fn literal_secrets_are_lifted_out() {
    let s = r#"{"nodes":[
      {"name":"T","type":"n8n-nodes-base.manualTrigger","typeVersion":1},
      {"name":"Call API","type":"n8n-nodes-base.httpRequest","typeVersion":4.2,"parameters":{
        "url":"https://x","headerParameters":{"parameters":[{"name":"Authorization","value":"Bearer abcdef123456"}]},
        "apiKey":"k-123", "bad":"={{ $json.a.map(x => { return x }) }}"}}],
      "connections":{"T":{"main":[[{"node":"Call API","type":"main","index":0}]]}}}"#;
    let (ir, v) = ir::compile_to_ir(s).unwrap();
    assert!(v.is_empty(), "{v:?}");
    let json = serialize::to_json(&ir);
    assert!(!json.contains("abcdef123456") && !json.contains("k-123"), "secret leaked into IR");
    assert_eq!(ir.secrets.len(), 2);
    assert!(matches!(ir.node("call_api").unwrap().param("bad"), Some(IrValue::Opaque { .. })));
}

#[test]
fn duplicate_slugs_are_disambiguated() {
    let s = r#"{"nodes":[{"name":"A b","type":"n8n-nodes-base.manualTrigger","typeVersion":1},
      {"name":"a-b","type":"n8n-nodes-base.noOp","typeVersion":1},{"name":"1st","type":"n8n-nodes-base.noOp","typeVersion":1}],"connections":{}}"#;
    let (ir, v) = ir::compile_to_ir(s).unwrap();
    assert!(v.is_empty());
    let ids: Vec<_> = ir.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, vec!["a_b", "a_b_2", "n_1st"]);
}

#[test]
fn validator_catches_corruption() {
    let mut ir = build("02_webhook_if.json");
    ir.edges[0].src_output = 9;
    ir.edges.push(ir::IrEdge { src: "ghost".into(), src_output: 0, dst: "vip".into(), dst_input: 0 });
    ir.nodes[0].op = "bogus".into();
    let rules: Vec<_> = validator::validate(&ir).into_iter().map(|v| v.rule).collect();
    for r in ["V020", "V022", "V005"] {
        assert!(rules.contains(&r), "missing {r}: {rules:?}");
    }
    assert!(serialize::from_json(&serialize::to_json(&ir)).is_err());
}

#[test]
fn versioning() {
    let ir = build("01_manual_set.json");
    let mut doc: serde_json::Value = serde_json::from_str(&serialize::to_json(&ir)).unwrap();
    doc["ir_version"] = "99.0.0".into();
    assert!(matches!(migrations::migrate(doc.clone()), Err(migrations::MigrationError::TooNew { .. })));
    doc["ir_version"] = "1.0.7".into();
    assert_eq!(migrations::migrate(doc).unwrap()["ir_version"], n8n2py::IR_VERSION);
    assert_eq!(builder::fnv1a(b"a"), 0xaf63dc4c8601ec8c);
}

#[test]
fn secret_headers_and_basic_auth_are_lifted() {
    let s = r#"{"nodes":[{"name":"T","type":"n8n-nodes-base.manualTrigger","typeVersion":1},
      {"name":"H","type":"n8n-nodes-base.httpRequest","typeVersion":4.2,"parameters":{"url":"https://x",
        "headerParameters":{"parameters":[{"name":"X-API-Key","value":"plainvalue42"},{"name":"Accept","value":"application/json"},
                                          {"name":"Authorization","value":"Basic dXNlcjpwYXNzd29yZA=="}]}}}],
      "connections":{"T":{"main":[[{"node":"H","type":"main","index":0}]]}}}"#;
    let (ir, v) = ir::compile_to_ir(s).unwrap();
    assert!(v.is_empty(), "{v:?}");
    let json = serialize::to_json(&ir);
    assert!(!json.contains("plainvalue42") && !json.contains("dXNlcjpwYXNzd29yZA"));
    assert!(json.contains("application/json"), "non-secret headers stay");
    assert_eq!(ir.secrets.len(), 2);
}

#[test]
fn switch_expression_mode_outputs() {
    let s = r#"{"nodes":[{"name":"T","type":"n8n-nodes-base.manualTrigger","typeVersion":1},
      {"name":"S","type":"n8n-nodes-base.switch","typeVersion":3.2,"parameters":{"mode":"expression","numberOutputs":3,"output":"={{ $json.i }}"}}],
      "connections":{"T":{"main":[[{"node":"S","type":"main","index":0}]]}}}"#;
    let (ir, v) = ir::compile_to_ir(s).unwrap();
    assert!(v.is_empty());
    assert_eq!(ir.node("s").unwrap().outputs.len(), 3);
    assert!(!ir.diagnostics.iter().any(|d| d.code == "IR101"));
}
