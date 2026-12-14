"""Generates hand-authored n8n export fixtures (n8n 1.x export format), simple -> complex."""
import json, pathlib

OUT = pathlib.Path(__file__).parent / "workflows"

def node(name, type_, ver, params, x, **extra):
    return {"id": name.lower().replace(" ", "-"), "name": name, "type": type_, "typeVersion": ver,
            "position": [x, 300], "parameters": params, **extra}

def conn(*pairs):
    c = {}
    for src, out_idx, dst in pairs:
        outs = c.setdefault(src, {"main": []})["main"]
        while len(outs) <= out_idx:
            outs.append([])
        outs[out_idx].append({"node": dst, "type": "main", "index": 0})
    return c

def wf(name, nodes, connections, **extra):
    return {"name": name, "nodes": nodes, "connections": connections, "active": False,
            "settings": {"executionOrder": "v1"}, "pinData": {}, **extra}

FIX = {
"01_manual_set.json": wf("Manual + Set",
  [node("When clicking 'Test workflow'", "n8n-nodes-base.manualTrigger", 1, {}, 0),
   node("Edit Fields", "n8n-nodes-base.set", 3.4, {"assignments": {"assignments": [
       {"id": "a1", "name": "greeting", "value": "=Hello {{ $json.name ?? 'world' }}", "type": "string"}]},
       "options": {}}, 220)],
  conn(("When clicking 'Test workflow'", 0, "Edit Fields"))),
"02_webhook_if.json": wf("Webhook + IF",
  [node("Webhook", "n8n-nodes-base.webhook", 2, {"httpMethod": "POST", "path": "lead", "responseMode": "lastNode"}, 0),
   node("Is VIP", "n8n-nodes-base.if", 2, {"conditions": {"options": {"caseSensitive": True, "typeValidation": "strict"},
       "conditions": [{"id": "c1", "leftValue": "={{ $json.body.amount }}", "rightValue": 1000,
       "operator": {"type": "number", "operation": "gt"}}], "combinator": "and"}, "options": {}}, 220),
   node("VIP", "n8n-nodes-base.set", 3.4, {"assignments": {"assignments": [{"id": "v", "name": "tier", "value": "vip", "type": "string"}]}}, 440),
   node("Regular", "n8n-nodes-base.noOp", 1, {}, 440)],
  conn(("Webhook", 0, "Is VIP"), ("Is VIP", 0, "VIP"), ("Is VIP", 1, "Regular")),
  pinData={"Webhook": [{"json": {"body": {"amount": 1500, "email": "a@example.com"}}}]}),
"03_schedule_http_switch.json": wf("Schedule + HTTP + Switch",
  [node("Schedule Trigger", "n8n-nodes-base.scheduleTrigger", 1.2, {"rule": {"interval": [{"field": "hours", "hoursInterval": 1}]}}, 0),
   node("Get Orders", "n8n-nodes-base.httpRequest", 4.2, {"method": "GET", "url": "=https://api.example.com/orders?since={{ $now.minus({hours: 1}).toISO() }}",
       "authentication": "genericCredentialType", "genericAuthType": "httpHeaderAuth", "options": {}}, 220,
       credentials={"httpHeaderAuth": {"id": "1", "name": "Orders API"}}, retryOnFail=True, maxTries=3, waitBetweenTries=2000),
   node("Split Out", "n8n-nodes-base.splitOut", 1, {"fieldToSplitOut": "orders", "options": {}}, 440),
   node("By Status", "n8n-nodes-base.switch", 3.2, {"rules": {"values": [
       {"conditions": {"conditions": [{"leftValue": "={{ $json.status }}", "rightValue": "paid", "operator": {"type": "string", "operation": "equals"}}], "combinator": "and"}, "outputKey": "paid"},
       {"conditions": {"conditions": [{"leftValue": "={{ $json.status }}", "rightValue": "refunded", "operator": {"type": "string", "operation": "equals"}}], "combinator": "and"}, "outputKey": "refunded"}]},
       "options": {"fallbackOutput": "extra"}}, 660),
   node("Paid", "n8n-nodes-base.noOp", 1, {}, 880), node("Refunded", "n8n-nodes-base.noOp", 1, {}, 880),
   node("Other", "n8n-nodes-base.noOp", 1, {}, 880)],
  conn(("Schedule Trigger", 0, "Get Orders"), ("Get Orders", 0, "Split Out"), ("Split Out", 0, "By Status"),
       ("By Status", 0, "Paid"), ("By Status", 1, "Refunded"), ("By Status", 2, "Other")),
  pinData={"Get Orders": [{"json": {"orders": [{"id": 1, "status": "paid"}, {"id": 2, "status": "refunded"}, {"id": 3, "status": "new"}]}}]}),
"04_loop_code_merge.json": wf("Loop + Code + Merge + Wait",
  [node("Start", "n8n-nodes-base.manualTrigger", 1, {}, 0),
   node("Make Items", "n8n-nodes-base.code", 2, {"jsCode": "return [1,2,3,4,5].map(n => ({ json: { n, sq: n * n } }));"}, 200),
   node("Loop Over Items", "n8n-nodes-base.splitInBatches", 3, {"batchSize": 2, "options": {}}, 400),
   node("Only Even", "n8n-nodes-base.filter", 2, {"conditions": {"conditions": [{"leftValue": "={{ $json.n % 2 }}", "rightValue": 0, "operator": {"type": "number", "operation": "equals"}}], "combinator": "and"}}, 600),
   node("Wait", "n8n-nodes-base.wait", 1.1, {"amount": 1, "unit": "seconds"}, 800),
   node("Lookup", "n8n-nodes-base.set", 3.4, {"assignments": {"assignments": [{"id": "s", "name": "label", "value": "=item-{{ $json.n }}-of-{{ $('Make Items').all().length }}", "type": "string"}]}, "options": {}}, 600),
   node("Merge", "n8n-nodes-base.merge", 3, {"mode": "append"}, 1000)],
  {**conn(("Start", 0, "Make Items"), ("Make Items", 0, "Loop Over Items"), ("Loop Over Items", 1, "Only Even"),
          ("Only Even", 0, "Wait"), ("Wait", 0, "Loop Over Items"), ("Loop Over Items", 0, "Lookup")),
   }),
"05_unsupported_node.json": wf("Unsupported node",
  [node("Start", "n8n-nodes-base.manualTrigger", 1, {}, 0),
   node("Some Vendor", "n8n-nodes-base.someUnknownVendor", 1, {"operation": "sync"}, 220)],
  conn(("Start", 0, "Some Vendor"))),
}
# Merge in fixture 04 gets two inputs (index 0 and 1)
c4 = FIX["04_loop_code_merge.json"]["connections"]
c4.setdefault("Lookup", {"main": [[]]})["main"][0].append({"node": "Merge", "type": "main", "index": 0})
c4["Make Items"]["main"][0].append({"node": "Merge", "type": "main", "index": 1})

if __name__ == "__main__":
    OUT.mkdir(exist_ok=True)
    for fn, data in FIX.items():
        (OUT / fn).write_text(json.dumps(data, indent=2), encoding="utf-8")
        print("wrote", fn)
