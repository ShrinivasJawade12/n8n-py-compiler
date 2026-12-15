# ADR-017: Respond to Webhook

Date: 2026-12-15 · Status: accepted

## Context
Two related blockers in the 600 templates: the Respond to Webhook node (27 templates) and
Webhook nodes set to "Respond: Using 'Respond to Webhook' Node" (28). Sources read:
n8n@2.50.11 `nodes-base/nodes/RespondToWebhook/RespondToWebhook.node.ts` and
`cli/src/webhooks/webhook-helpers.ts`, `webhook-responder.ts`, `response-helper.ts`.

## n8n behaviour reproduced
- The HTTP response is sent **as soon as** the Respond node runs; the workflow keeps running.
- Only the first response counts; later Respond nodes change nothing.
- The workflow ends without reaching a Respond node → empty body with the Webhook's status code.
- The workflow fails before responding → 500 `{"message": "Error in workflow"}`.
- Body encoding as Express does it: bytes raw, strings `text/html; charset=utf-8`, anything else
  JSON. Header names are lower-cased.
- Respond With: all items, first item (default), JSON, text, binary (content type and length from
  the file), redirect (307 unless a code is set), no data; "Put response in field" (lodash path).
- Version 1.1+: error "No Webhook node found in the workflow" when no Webhook, Form Trigger,
  Chat Trigger or Wait node is upstream. 1.3 always has a second "response" output; 1.4+ only
  with "Enable Response Output".

## How
- `Execution.respond()` records the first response; the webhook server waits for either that
  response or the end of the run (`asyncio.wait`), then answers. Runs outside a server (CLI,
  generated tests) keep the response on `Execution.response`.
- `runtime/lodash.py` is now part of the core runtime (the Respond node uses lodash `set`).
  Found because the compiler's own check of the generated project failed when it was not.

## Refused, with a reason
JWT responses, streaming (Webhook "streaming" mode and the node's streaming option), and Chat
Trigger "respond using nodes" (n8n puts the execution to wait for the next chat message).

## Result
- Sample `tests/fixtures/workflows/08_respond_to_webhook.json` compiles to SUCCESS; calling the
  generated app gives 201 + JSON for a valid order and 422 + text for an invalid one.
- 6 new server tests (98 Python tests in all), 111 Rust tests.
- 600 templates: fully convertible 32 → 38; both Respond to Webhook blockers are gone.
