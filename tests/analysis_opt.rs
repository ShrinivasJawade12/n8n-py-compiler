use n8n2py::analysis;
use n8n2py::ir::{self, serialize, validator, IrValue};
use n8n2py::optimize::{optimize, OptOptions};
use serde_json::json;

fn fixture(name: &str) -> ir::IrWorkflow {
    let s = std::fs::read_to_string(format!("{}/tests/fixtures/workflows/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    ir::compile_to_ir(&s).unwrap().0
}

fn build(src: &str) -> ir::IrWorkflow {
    let (ir, v) = ir::compile_to_ir(src).unwrap();
    assert!(v.is_empty(), "{v:?}");
    ir
}

/// Minimal workflow builder: (name, short type, version, params) + edges (src, out, dst, in).
fn wf(nodes: &[(&str, &str, f64, serde_json::Value)], edges: &[(&str, usize, &str, usize)]) -> String {
    let nodes: Vec<_> = nodes
        .iter()
        .enumerate()
        .map(|(i, (n, t, v, p))| json!({"name": n, "type": format!("n8n-nodes-base.{t}"), "typeVersion": v, "parameters": p, "position": [i * 200, 0]}))
        .collect();
    let mut conns = serde_json::Map::new();
    for (s, o, d, i) in edges {
        let outs = conns.entry(s.to_string()).or_insert(json!({"main": []}));
        let arr = outs["main"].as_array_mut().unwrap();
        while arr.len() <= *o {
            arr.push(json!([]));
        }
        arr[*o].as_array_mut().unwrap().push(json!({"node": d, "type": "main", "index": i}));
    }
    json!({"name": "t", "nodes": nodes, "connections": conns, "settings": {"executionOrder": "v1"}}).to_string()
}

const ALL: &[&str] =
    &["01_manual_set.json", "02_webhook_if.json", "03_schedule_http_switch.json", "04_loop_code_merge.json", "05_unsupported_node.json"];

#[test]
fn cfg_report_on_fixtures() {
    let ir = fixture("04_loop_code_merge.json");
    let a = analysis::run(&ir);
    assert_eq!(a.cfg.loops.len(), 1);
    assert_eq!(a.cfg.loops[0].headers, vec!["loop_over_items"]);
    assert!(a.cfg.merge_points.contains(&"merge".to_string()));
    assert!(a.cfg.merge_points.contains(&"loop_over_items".to_string()));
    assert!(a.cfg.branch_points.contains(&"loop_over_items".to_string()));
    assert_eq!(a.cfg.schedule.len(), ir.nodes.len());
    assert_eq!(a.cfg.schedule[0], "start");
    assert!(a.cfg.unreachable.is_empty());
    assert_eq!(a.deps.implicit.get("lookup").unwrap().iter().collect::<Vec<_>>(), vec!["make_items"]);
    assert!(a.deps.capabilities.contains("js_translation"));

    let a = analysis::run(&fixture("03_schedule_http_switch.json"));
    assert_eq!(a.cfg.paths.len(), 3, "one path per switch output");
    assert!(a.deps.external_hosts.contains("api.example.com"));
    assert!(a.deps.capabilities.contains("scheduler") && a.deps.capabilities.contains("http_client"));
    assert_eq!(a.deps.credentials, vec!["CRED_HTTPHEADERAUTH_ORDERS_API"]);
    assert_eq!(a.cfg.branch_points, vec!["by_status"]);
}

#[test]
fn v1_schedule_is_depth_first_legacy_breadth_first() {
    let mk = |order: &str| {
        let s = wf(
            &[
                ("T", "manualTrigger", 1.0, json!({})),
                ("A", "noOp", 1.0, json!({})),
                ("B", "noOp", 1.0, json!({})),
                ("A2", "noOp", 1.0, json!({})),
            ],
            &[("T", 0, "A", 0), ("T", 0, "B", 0), ("A", 0, "A2", 0)],
        )
        .replace("\"v1\"", &format!("\"{order}\""));
        analysis::run(&build(&s)).cfg.schedule
    };
    assert_eq!(mk("v1"), vec!["t", "a", "a2", "b"]);
    assert_eq!(mk("v0"), vec!["t", "a", "b", "a2"]);
}

#[test]
fn dataflow_and_types() {
    let s = wf(
        &[
            ("T", "manualTrigger", 1.0, json!({})),
            ("Set", "set", 3.4, json!({"assignments": {"assignments": [{"name": "total", "value": "={{ 1 + 1 }}", "type": "number"}]}})),
            (
                "Check",
                "if",
                2.0,
                json!({"conditions": {"conditions": [
                {"leftValue": "={{ $json.total }}", "rightValue": "5", "operator": {"type": "number", "operation": "gt"}},
                {"leftValue": "={{ $json.missing }}", "rightValue": 1, "operator": {"type": "number", "operation": "gt"}}], "combinator": "and"}}),
            ),
            ("Y", "noOp", 1.0, json!({})),
        ],
        &[("T", 0, "Set", 0), ("Set", 0, "Check", 0), ("Check", 0, "Y", 0)],
    );
    let a = analysis::run(&build(&s));
    assert!(a.dataflow.nodes["set"].writes.contains("total"));
    assert!(a.dataflow.nodes["check"].reads_item);
    assert_eq!(a.types.fields["set"]["total"], analysis::types::Ty::Number);
    let codes: Vec<_> = a.types.diagnostics.iter().map(|d| (d.code.as_str(), d.param.clone().unwrap_or_default())).collect();
    assert!(codes.contains(&("T001", "conditions.conditions[0].rightValue".into())), "{codes:?}");
    assert!(codes.iter().any(|(c, _)| *c == "T002"), "missing field detected: {codes:?}");
    assert!(!codes.iter().any(|(c, p)| *c == "T001" && p.ends_with("[0].leftValue")), "unknown types never warn");
}

#[test]
fn optimizations_on_fixtures_stay_valid_and_deterministic() {
    for f in ALL {
        let mut a = fixture(f);
        let mut b = fixture(f);
        optimize(&mut a, &OptOptions::on());
        optimize(&mut b, &OptOptions::on());
        assert_eq!(a, b, "{f}: not deterministic");
        assert!(validator::validate(&a).is_empty(), "{f}");
        assert_eq!(serialize::from_json(&serialize::to_json(&a)).unwrap(), a, "{f}");
        assert!(!a.triggers.is_empty());
    }
    let mut off = fixture("04_loop_code_merge.json");
    let mut before = off.clone();
    assert!(optimize(&mut off, &OptOptions::off()).is_empty());
    assert_eq!(off.requirements, vec!["js_translation"], "requirements computed even with --no-opt");
    before.requirements = off.requirements.clone();
    assert_eq!(off, before, "--no-opt changes nothing else");
}

#[test]
fn folding_and_simplification() {
    let s = wf(
        &[
            ("T", "manualTrigger", 1.0, json!({})),
            (
                "S",
                "set",
                3.4,
                json!({
                    "a": "={{ 1 + 2 }}",
                    "b": "=n={{ 2 * 3 }}!",
                    "c": "={{ $now.toISO() }}",
                    "d": "={{ true ? $json.x : $json.y }}",
                    "e": "=v{{ $json.x }}-{{ 'k' + 1 }}",
                    "f": "={{ 1 / 0 }}",
                    "g": "=x{{ null }}"
                }),
            ),
        ],
        &[("T", 0, "S", 0)],
    );
    let mut ir = build(&s);
    optimize(&mut ir, &OptOptions::on());
    let n = ir.node("s").unwrap();
    assert_eq!(n.param("a"), Some(&IrValue::Const { v: json!(3) }));
    assert_eq!(n.param("b"), Some(&IrValue::Const { v: json!("n=6!") }));
    assert!(matches!(n.param("c"), Some(IrValue::Expr { .. })), "impure kept");
    match n.param("d") {
        Some(IrValue::Expr { info, .. }) => assert_eq!(info.json_paths.iter().collect::<Vec<_>>(), vec!["x"]),
        o => panic!("{o:?}"),
    }
    match n.param("e") {
        Some(IrValue::Template { parts, .. }) => assert_eq!(parts.len(), 3, "literal parts merged: {parts:?}"),
        o => panic!("{o:?}"),
    }
    assert!(matches!(n.param("f"), Some(IrValue::Expr { .. })), "Infinity not folded");
    assert!(matches!(n.param("g"), Some(IrValue::Template { .. })), "null in template not folded");
    assert!(ir.optimizations.contains(&"const_fold".to_string()));
}

#[test]
fn noop_disabled_and_dead_nodes() {
    let s = wf(
        &[
            ("T", "manualTrigger", 1.0, json!({})),
            ("Pass", "noOp", 1.0, json!({})),
            ("S", "set", 3.4, json!({})),
            ("End", "noOp", 1.0, json!({})),
            ("Orphan", "set", 3.4, json!({})),
            ("Used Orphan", "set", 3.4, json!({})),
            ("Reader", "set", 3.4, json!({"v": "={{ $('Used Orphan').item.json.a }}"})),
        ],
        &[("T", 0, "Pass", 0), ("Pass", 0, "S", 0), ("S", 0, "End", 0), ("End", 0, "Reader", 0)],
    );
    let mut ir = build(&s);
    optimize(&mut ir, &OptOptions::on());
    let ids: Vec<_> = ir.nodes.iter().map(|n| n.id.as_str()).collect();
    assert!(!ids.contains(&"pass") && !ids.contains(&"end"), "{ids:?}");
    assert!(!ids.contains(&"orphan"));
    assert!(ids.contains(&"used_orphan"), "referenced nodes are kept");
    assert!(ir.edges.iter().any(|e| e.src == "t" && e.dst == "s"));
    assert!(ir.edges.iter().any(|e| e.src == "s" && e.dst == "reader"));

    // Sink no-ops and fan-out siblings are kept (last-node / ordering semantics).
    let s = wf(
        &[
            ("T", "manualTrigger", 1.0, json!({})),
            ("Sink", "noOp", 1.0, json!({})),
            ("Fan", "noOp", 1.0, json!({})),
            ("X", "set", 3.4, json!({})),
        ],
        &[("T", 0, "Sink", 0), ("T", 0, "Fan", 0), ("Fan", 0, "X", 0)],
    );
    let mut ir = build(&s);
    optimize(&mut ir, &OptOptions::on());
    assert_eq!(ir.nodes.len(), 4);

    // Disabled middle node is elided like a pass-through.
    let s = wf(
        &[("T", "manualTrigger", 1.0, json!({})), ("Off", "set", 3.4, json!({})), ("X", "set", 3.4, json!({}))],
        &[("T", 0, "Off", 0), ("Off", 0, "X", 0)],
    )
    .replace("\"name\":\"Off\"", "\"name\":\"Off\",\"disabled\":true");
    let mut ir = build(&s);
    optimize(&mut ir, &OptOptions::on());
    assert!(ir.node("off").is_none());
}

#[test]
fn code_node_text_protects_referenced_nodes() {
    let s = wf(
        &[
            ("T", "manualTrigger", 1.0, json!({})),
            ("Hidden", "noOp", 1.0, json!({})),
            ("C", "code", 2.0, json!({"jsCode": "return $('Hidden').all();"})),
            ("Z", "set", 3.4, json!({})),
        ],
        &[("T", 0, "Hidden", 0), ("Hidden", 0, "C", 0), ("C", 0, "Z", 0)],
    );
    let mut ir = build(&s);
    optimize(&mut ir, &OptOptions::on());
    assert!(ir.node("hidden").is_some());
}

#[test]
fn constant_if_and_filter() {
    let cond = |l: serde_json::Value, op: &str, r: serde_json::Value| json!({"conditions": {"conditions": [{"leftValue": l, "rightValue": r, "operator": {"type": "number", "operation": op}}], "combinator": "and"}});
    let s = wf(
        &[
            ("T", "manualTrigger", 1.0, json!({})),
            ("If", "if", 2.0, cond(json!("={{ 2 + 3 }}"), "gt", json!(3))),
            ("Yes", "set", 3.4, json!({})),
            ("No", "set", 3.4, json!({})),
            ("Dyn", "if", 2.0, cond(json!("={{ $json.n }}"), "gt", json!(3))),
            ("A", "set", 3.4, json!({})),
        ],
        &[("T", 0, "If", 0), ("If", 0, "Yes", 0), ("If", 1, "No", 0), ("Yes", 0, "Dyn", 0), ("Dyn", 0, "A", 0)],
    );
    let mut ir = build(&s);
    optimize(&mut ir, &OptOptions::on());
    assert!(ir.node("if").is_none() && ir.node("no").is_none(), "{:?}", ir.nodes.iter().map(|n| &n.id).collect::<Vec<_>>());
    assert!(ir.edges.iter().any(|e| e.src == "t" && e.dst == "yes"));
    assert!(ir.node("dyn").is_some(), "dynamic conditions untouched");

    let mut skipped = build(&s);
    let opts = OptOptions { enabled: true, skip: ["const_branch".to_string()].into() };
    optimize(&mut skipped, &opts);
    assert!(skipped.node("if").is_some(), "individual passes can be disabled");
}

#[test]
fn shared_expressions_are_annotated() {
    let e = "={{ $json.price * $json.qty * 1.2 }}";
    let s = wf(
        &[("T", "manualTrigger", 1.0, json!({})), ("A", "set", 3.4, json!({"x": e})), ("B", "set", 3.4, json!({"y": e}))],
        &[("T", 0, "A", 0), ("A", 0, "B", 0)],
    );
    let mut ir = build(&s);
    optimize(&mut ir, &OptOptions::on());
    assert_eq!(ir.shared_exprs.len(), 1);
    assert_eq!(ir.shared_exprs[0].uses, vec![("a".to_string(), "x".to_string()), ("b".to_string(), "y".to_string())]);
}

#[test]
fn ir_1_0_documents_still_load() {
    let ir = fixture("01_manual_set.json");
    let mut doc: serde_json::Value = serde_json::from_str(&serialize::to_json(&ir)).unwrap();
    doc["ir_version"] = "1.0.0".into();
    doc.as_object_mut().unwrap().remove("shared_exprs");
    doc.as_object_mut().unwrap().remove("optimizations");
    assert!(serialize::from_json(&doc.to_string()).is_ok());
}

#[test]
fn branch_analysis_and_unreachable_paths() {
    let cond = |op: &str| json!({"conditions": {"conditions": [{"leftValue": 1, "rightValue": 2, "operator": {"type": "number", "operation": op}}], "combinator": "and"}});
    let s = wf(
        &[
            ("T", "manualTrigger", 1.0, json!({})),
            ("If", "if", 2.0, cond("gt")),
            ("Yes", "set", 3.4, json!({})),
            ("No", "set", 3.4, json!({})),
            ("After Yes", "set", 3.4, json!({})),
        ],
        &[("T", 0, "If", 0), ("If", 0, "Yes", 0), ("If", 1, "No", 0), ("Yes", 0, "After Yes", 0)],
    );
    let a = analysis::run(&build(&s));
    let b = &a.flow.branches[0];
    assert_eq!(b.outputs[0].status, analysis::flow::OutputStatus::Never);
    assert_eq!(b.outputs[1].status, analysis::flow::OutputStatus::Always);
    assert_eq!(a.flow.statically_unreachable, vec!["after_yes", "yes"]);
    let codes: Vec<_> = a.diagnostics().iter().map(|d| d.code.clone()).collect();
    assert!(codes.contains(&"F001".into()) && codes.contains(&"F002".into()));
}

#[test]
fn merge_and_loop_structure() {
    let a = analysis::run(&fixture("04_loop_code_merge.json"));
    assert_eq!(a.flow.merges[0].mode, "append");
    assert_eq!(a.flow.merges[0].connected_inputs, vec![0, 1]);
    let l = &a.flow.loops[0];
    assert!(l.loop_returns && l.done_connected);
    assert_eq!(l.batch_size, Some(2));

    let s = wf(
        &[
            ("T", "manualTrigger", 1.0, json!({})),
            ("Loop", "splitInBatches", 3.0, json!({"batchSize": 0})),
            ("X", "set", 3.4, json!({})),
            ("M", "merge", 3.0, json!({"mode": "combine", "combineBy": "combineByFields"})),
        ],
        &[("T", 0, "Loop", 0), ("Loop", 1, "X", 0), ("X", 0, "M", 0)],
    );
    let a = analysis::run(&build(&s));
    let codes: Vec<_> = a.diagnostics().iter().map(|d| d.code.clone()).collect();
    for c in ["L001", "L002", "M001"] {
        assert!(codes.contains(&c.to_string()), "missing {c}: {codes:?}");
    }
    assert_eq!(a.flow.merges[0].mode, "combine:combineByFields");
}

#[test]
fn item_modes_and_paired_item_lineage() {
    let s = wf(
        &[
            ("T", "manualTrigger", 1.0, json!({})),
            ("Src", "set", 3.4, json!({})),
            ("Agg", "code", 2.0, json!({"jsCode": "return [{json:{n: items.length}}]"})),
            ("Each", "code", 2.0, json!({"mode": "runOnceForEachItem", "jsCode": "return $json"})),
            ("Bad", "set", 3.4, json!({"v": "={{ $('Src').item.json.a }}"})),
            ("Ok", "set", 3.4, json!({"v": "={{ $('Src').first().json.a }}", "w": "={{ $('Each').item.json.b }}"})),
        ],
        &[("T", 0, "Src", 0), ("Src", 0, "Agg", 0), ("Agg", 0, "Bad", 0), ("Src", 0, "Each", 0), ("Each", 0, "Ok", 0)],
    );
    let a = analysis::run(&build(&s));
    use analysis::items::{Accessor, ItemMode};
    assert_eq!(a.items.modes["agg"], ItemMode::AllItems);
    assert_eq!(a.items.modes["each"], ItemMode::OneToOne);
    assert_eq!(a.items.modes["t"], ItemMode::Source);
    let d001: Vec<_> = a.items.diagnostics.iter().filter(|d| d.code == "D001").map(|d| d.node.clone().unwrap()).collect();
    assert_eq!(d001, vec!["bad"]);
    assert!(a.items.refs.iter().any(|r| r.node == "ok" && r.target == "src" && r.accessor == Accessor::Positional));
    assert!(a.items.refs.iter().any(|r| r.node == "ok" && r.target == "each" && r.accessor == Accessor::Item));
}

#[test]
fn schema_propagates_through_passthrough_nodes() {
    let s = wf(
        &[
            ("Hook", "webhook", 2.0, json!({"path": "x"})),
            (
                "S",
                "set",
                3.4,
                json!({"assignments": {"assignments": [{"name": "items", "value": "=a", "type": "string"}, {"name": "id", "value": "1", "type": "number"}]}}),
            ),
            ("Wait", "wait", 1.1, json!({})),
            (
                "F",
                "filter",
                2.0,
                json!({"conditions": {"conditions": [{"leftValue": "={{ $json.nope }}", "rightValue": 1, "operator": {"type": "number", "operation": "gt"}}]}}),
            ),
            ("Split", "splitOut", 1.0, json!({"fieldToSplitOut": "items"})),
            ("Body", "set", 3.4, json!({"v": "={{ $json.body.x }}"})),
        ],
        &[("Hook", 0, "S", 0), ("S", 0, "Wait", 0), ("Wait", 0, "F", 0), ("F", 0, "Split", 0), ("Hook", 0, "Body", 0)],
    );
    let a = analysis::run(&build(&s));
    assert!(a.types.schemas["wait"].fields.contains_key("id"), "schema flows through Wait");
    let msgs: Vec<_> = a.types.diagnostics.iter().map(|d| (d.code.as_str(), d.node.clone().unwrap())).collect();
    assert!(msgs.contains(&("T002", "f".into())), "{msgs:?}");
    assert!(msgs.contains(&("T003", "split".into())), "string field is not splittable: {msgs:?}");
    assert!(!msgs.iter().any(|(_, n)| n == "body"), "webhook body is known: {msgs:?}");
}

#[test]
fn redundant_operations_removed() {
    let fc = json!({"conditions": {"conditions": [{"leftValue": "={{ $json.n }}", "rightValue": 3, "operator": {"type": "number", "operation": "gt"}}], "combinator": "and"}});
    let s = wf(
        &[
            ("T", "manualTrigger", 1.0, json!({})),
            ("Keep All", "set", 3.4, json!({"includeOtherFields": true, "assignments": {"assignments": []}, "options": {}})),
            ("F1", "filter", 2.0, fc.clone()),
            ("F2", "filter", 2.0, fc),
            ("Real Set", "set", 3.4, json!({"assignments": {"assignments": [{"name": "a", "value": "x", "type": "string"}]}})),
            ("End", "set", 3.4, json!({})),
        ],
        &[("T", 0, "Keep All", 0), ("Keep All", 0, "F1", 0), ("F1", 0, "F2", 0), ("F2", 0, "Real Set", 0), ("Real Set", 0, "End", 0)],
    );
    let mut ir = build(&s);
    let log = optimize(&mut ir, &OptOptions::on());
    let ids: Vec<_> = ir.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, vec!["t", "keep_all", "f1", "real_set", "end"], "empty Edit Fields kept (may strip binary): {log:?}");
    assert!(ir.optimizations.contains(&"redundant_ops".to_string()));
}

#[test]
fn dependency_pruning_and_requirements() {
    let s = wf(
        &[
            ("T", "manualTrigger", 1.0, json!({})),
            ("Dead Http", "httpRequest", 4.2, json!({"url": "https://x.io", "apiKey": "abcdef"})),
            ("H", "httpRequest", 4.2, json!({"url": "https://y.io"})),
            ("S", "set", 3.4, json!({})),
        ],
        &[("T", 0, "H", 0), ("H", 0, "S", 0)],
    )
    .replace("\"name\":\"Dead Http\"", "\"name\":\"Dead Http\",\"credentials\":{\"httpBasicAuth\":{\"id\":\"9\",\"name\":\"Old\"}}");
    let mut ir = build(&s);
    assert_eq!((ir.credentials.len(), ir.secrets.len()), (1, 1));
    optimize(&mut ir, &OptOptions::on());
    assert!(ir.credentials.is_empty() && ir.secrets.is_empty(), "unused credentials/secrets dropped with the dead node");
    assert_eq!(ir.requirements, vec!["http_client"]);
}
