# ADR-013: AI (LangChain) nodes — the generated code calls model APIs (2026-12-14)

Status: accepted. Requested by the user ("all the things of agentic AI should be in it").

## Decision
The **compiler stays 100% deterministic** (no AI is used to compile). Where an n8n workflow
calls an AI model, the **generated Python** calls the same provider API at runtime, with the
API key read from environment variables — the same thing the n8n workflow does.

## Model
- IR 1.3 adds `attachments`: n8n's AI sub-connections (`ai_languageModel`, `ai_tool`,
  `ai_memory`, `ai_outputParser`, …) are kept as `{kind, src, dst, index}` instead of being
  dropped (was warning IR103). New node kind `sub`: a sub-node never runs in the main flow; it
  configures the node it is attached to, and its parameters are evaluated against that node's
  current item (as in n8n). Sub-nodes attached to reachable nodes count as reachable, so the
  optimizer keeps them. Validator rules V042/V043.
- Generated graph: `NodeSpec.params` (every node's compiled PARAMS) and
  `Workflow.attachments = {parent: {kind: [sub-node ids]}}`.
- Runtime `runtime/nodes/ai.py` (httpx only; no LangChain dependency).

## Supported
| n8n node | Behaviour |
|---|---|
| Chat Trigger 1.0–1.3 | `POST /webhook/<node id>/chat {chatInput, sessionId}`; `main.py run` prompts on the console |
| AI Agent 1.6–2.2 (tools agent) | system message, prompt auto (`chatInput`) / define / guardrails, native tool calling loop, max iterations, memory, output parser, intermediate steps, fallback model |
| Basic LLM Chain 1.3–1.7 | prompt + extra messages; `{text}` or `{output}` with a parser |
| OpenAI 1.0–1.8 | Text → Message a Model (other resources reported as unsupported) |
| Information Extractor 1.0–1.2 | from attributes / JSON example / JSON schema → `{output}` |
| Text Classifier 1.0–1.1 | one output per category, multi-class, fallback discard/other |
| Sentiment Analysis 1.0–1.1 | one output per category, optional detailed results |
| Chat models | OpenAI, Azure OpenAI, OpenRouter, Groq, DeepSeek, Mistral, xAI, Ollama (OpenAI-compatible API), Anthropic (Messages API), Google Gemini (generateContent) |
| Memory | Simple Memory (window buffer; in-process, per session id) |
| Output parsers | Structured (JSON example or schema; validated), Item List, Auto-fixing |
| Tools | Calculator (arithmetic-only evaluator, no `eval`), Think, Wikipedia |

## Not yet (reported as unsupported, never guessed)
Vector stores / embeddings / document loaders / text splitters (RAG), summarization chain,
Postgres/Redis memory, Code tool, HTTP Request tool, Workflow tool, MCP client, OpenAI
image/audio/assistant operations, models whose default is unknown when the export omits it.

## Testing
- `runtime_py/tests/test_ai.py` (12 tests): simulated OpenAI, Anthropic, Gemini and
  OpenAI-compatible providers check request URLs, headers, bodies, the tool-calling round
  trip in each provider's format, memory across executions, parser validation, classifier
  routing, the "No prompt specified" error, and that the calculator rejects non-arithmetic.
- Generated projects: tests give every model a placeholder reply. That exercises the
  wiring; anything that needs a real answer (a parser, a classifier) is reported
  **unverified**, never passed. Real model behaviour is not tested (no API calls in the sandbox).
