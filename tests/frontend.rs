use n8n2py::diagnostics::Severity;
use n8n2py::frontend::{self, ast::*, FrontendOutput};

fn fixture(name: &str) -> FrontendOutput {
    let p = format!("{}/tests/fixtures/workflows/{name}", env!("CARGO_MANIFEST_DIR"));
    frontend::run(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn codes(o: &FrontendOutput) -> Vec<&'static str> {
    o.diagnostics.iter().map(|d| d.code).collect()
}

#[test]
fn manual_set_is_clean() {
    let o = fixture("01_manual_set.json");
    assert!(o.diagnostics.is_empty(), "{:?}", o.diagnostics);
    assert_eq!(o.workflow.triggers[0].kind, TriggerKind::Manual);
    assert_eq!(o.workflow.settings.execution_order, ExecutionOrder::V1);
    let set = o.workflow.node("Edit Fields").unwrap();
    let mut found = vec![];
    set.param("assignments").unwrap().for_each_expr("assignments", &mut |p, e| found.push((p.to_string(), e.info.json_paths.clone())));
    assert_eq!(found.len(), 1);
    assert!(found[0].1.contains("name"));
}

#[test]
fn webhook_if_branches_and_pin_data() {
    let o = fixture("02_webhook_if.json");
    assert!(codes(&o).is_empty(), "{:?}", o.diagnostics);
    let c: Vec<_> = o.workflow.connections.iter().filter(|c| c.source == "Is VIP").map(|c| (c.source_output, c.target.as_str())).collect();
    assert!(c.contains(&(0, "VIP")) && c.contains(&(1, "Regular")));
    assert_eq!(o.workflow.pin_data["Webhook"].len(), 1);
}

#[test]
fn http_retry_credentials_impure() {
    let o = fixture("03_schedule_http_switch.json");
    let http = o.workflow.node("Get Orders").unwrap();
    assert!(http.retry.enabled && http.retry.max_tries == 3 && http.retry.wait_ms == 2000);
    assert_eq!(http.credentials[0].cred_type, "httpHeaderAuth");
    let ParamValue::Expr(url) = http.param("url").unwrap() else { panic!() };
    assert!(url.info.impure && !url.single);
    assert!(o.symbols.credential_types.contains("httpHeaderAuth"));
    assert_eq!(o.symbols.nodes["By Status"].outputs_used.len(), 3);
}

#[test]
fn loop_is_info_not_warning_and_merge_has_two_inputs() {
    let o = fixture("04_loop_code_merge.json");
    assert!(codes(&o).contains(&"I040"), "{:?}", o.diagnostics);
    assert!(!codes(&o).contains(&"W041"));
    assert!(!o.diagnostics.iter().any(|d| d.severity == Severity::Error));
    assert_eq!(o.symbols.nodes["Merge"].inputs_used.len(), 2);
    let refs = &o.symbols.nodes["Lookup"].expressions[0].info.node_refs;
    assert!(refs.contains("Make Items"));
}

#[test]
fn unsupported_node_reported() {
    let o = fixture("05_unsupported_node.json");
    let d = o.diagnostics.iter().find(|d| d.code == "W020").unwrap();
    assert_eq!(d.node.as_deref(), Some("Some Vendor"));
}

#[test]
fn semantic_errors() {
    let src = r#"{"nodes":[
      {"name":"A","type":"n8n-nodes-base.manualTrigger","typeVersion":1,"id":"x"},
      {"name":"B","type":"n8n-nodes-base.set","typeVersion":9,"id":"x","parameters":{"v":"={{ $('Nope').item.json.a }}","w":"={{ $('C').item.json.a }}","bad":"={{ let q = 1 }}"}},
      {"name":"C","type":"n8n-nodes-base.noOp","typeVersion":1},
      {"name":"D","type":"n8n-nodes-base.noOp","typeVersion":1},
      {"name":"E","type":"n8n-nodes-base.noOp","typeVersion":1}],
     "connections":{"A":{"main":[[{"node":"B","type":"main","index":0},{"node":"Ghost","type":"main","index":0}]]},
                    "B":{"main":[[{"node":"C","type":"main","index":0}]]},
                    "D":{"main":[[{"node":"E","type":"main","index":0}]]},
                    "E":{"main":[[{"node":"D","type":"main","index":0}]]}}}"#;
    let o = frontend::run(src).unwrap();
    let c = codes(&o);
    for want in ["E002", "E004", "E012", "W013", "W021", "W030", "W011", "W041"] {
        assert!(c.contains(&want), "missing {want} in {c:?}");
    }
    assert_eq!(o.diagnostics[0].severity, Severity::Error, "errors sorted first");
}

#[test]
fn invalid_json_fails() {
    assert!(frontend::run("{not json").is_err());
    assert!(frontend::run(r#"{"name":"x"}"#).is_err());
}

#[test]
fn wrapped_exports_accepted() {
    let inner = r#"{"nodes":[{"name":"A","type":"n8n-nodes-base.manualTrigger","typeVersion":1}],"connections":{}}"#;
    assert!(frontend::run(&format!("[{inner}]")).is_ok());
    assert!(frontend::run(&format!(r#"{{"data":{inner}}}"#)).is_ok());
}
