"""AI nodes (`@n8n/n8n-nodes-langchain`): AI Agent, Basic LLM Chain, OpenAI, Information
Extractor, Text Classifier, Sentiment Analysis, and their sub-nodes (chat models, memory,
tools, output parsers).

The migrated program calls the model provider's HTTP API directly (httpx), exactly where the
n8n workflow called it. Sub-nodes are not executed in the main flow; they are attached to the
node that uses them and their parameters are evaluated against that node's current item.

Providers: OpenAI and every OpenAI-compatible API (OpenRouter, Groq, DeepSeek, Mistral, xAI,
Ollama, Azure OpenAI), Anthropic, Google Gemini. Tool calling uses each provider's native
function-calling format.
"""
from __future__ import annotations

import ast
import json
import operator
import re
from typing import Any, Optional

import httpx

from ..engine import NodeContext, NodeSpec
from ..items import Item
from ..jsvalues import U, JSError, Unsupported, to_json_value, to_str, truthy

Outputs = list[list[Item]]
Message = dict[str, Any]

# ----------------------------------------------------------------------------- sub-node params


def sub_param(ctx: NodeContext, spec: NodeSpec, path: str, item: Optional[Item], i: int, default: Any = None) -> Any:
    """A sub-node parameter, evaluated against the parent node's current item."""
    from ..context import ExprContext

    cur: Any = spec.params or {}
    for part in path.split("."):
        if not isinstance(cur, dict) or part not in cur:
            return default
        cur = cur[part]
    sub_ctx = NodeContext(ctx.ex, spec, ctx.inputs)
    sub_ctx.expr_ctx = lambda it, idx: ExprContext(ctx.ex, spec.name, it, idx, ctx.inputs[0] if ctx.inputs else [])  # type: ignore[method-assign]
    v = sub_ctx.resolve(cur, item, i)
    return default if v is U else v


def _rl(v: Any) -> Any:
    """Resource-locator values (`{"__rl": true, "value": ..., "mode": ...}`) → their value."""
    return v.get("value") if isinstance(v, dict) and "value" in v else v


def _client(ctx: NodeContext, node_id: str) -> httpx.AsyncClient:
    transport = ctx.ex.http
    if isinstance(transport, dict):  # tests inject per-node mock transports
        transport = transport.get(node_id) or transport.get(ctx.spec.id) or transport.get("*")
    return httpx.AsyncClient(transport=transport, follow_redirects=True)


class ModelError(JSError):
    pass


# ----------------------------------------------------------------------------- chat models

OPENAI_COMPAT = {
    # n8n short type: (credential base-URL field, default base URL)
    "lmChatOpenAi": ("url", "https://api.openai.com/v1"),
    "lmChatOpenRouter": ("url", "https://openrouter.ai/api/v1"),
    "lmChatGroq": ("url", "https://api.groq.com/openai/v1"),
    "lmChatDeepSeek": ("url", "https://api.deepseek.com"),
    "lmChatMistralCloud": ("url", "https://api.mistral.ai/v1"),
    "lmChatXAiGrok": ("url", "https://api.x.ai/v1"),
    "lmChatOllama": ("baseurl", "http://localhost:11434"),
}


def _short(spec: NodeSpec) -> str:
    return spec.type.rsplit(".", 1)[-1]


# Default `model` per lmChatAnthropic version (n8n 2.50.11 LmChatAnthropic.node.ts).
_ANTHROPIC_DEFAULT = {1.3: "claude-sonnet-4-5-20250929", 1.4: "claude-sonnet-4-6", 1.5: "claude-sonnet-4-6", 1.6: "claude-sonnet-5"}


class ChatModel:
    """One chat-model sub-node, bound to the parent's current item."""

    def __init__(self, ctx: NodeContext, spec: NodeSpec, item: Optional[Item], i: int) -> None:
        self.ctx, self.spec, self.kind = ctx, spec, _short(spec)
        p = lambda path, d=None: sub_param(ctx, spec, path, item, i, d)  # noqa: E731
        # Defaults as declared by n8n 2.50.11 for each node version (an export omits a parameter
        # that still has its default value).
        default_model = {"lmChatOpenAi": "gpt-5-mini" if spec.version >= 1.2 else "gpt-4o-mini",
                         "lmChatGoogleGemini": "models/gemini-3-flash-preview" if spec.version >= 1.1 else "models/gemini-2.5-flash",
                         "lmChatDeepSeek": "deepseek-flash" if spec.version >= 1.1 else "deepseek-chat",
                         "lmChatAnthropic": _ANTHROPIC_DEFAULT.get(spec.version)}.get(self.kind)
        self.model = to_str(_rl(p("modelName") if self.kind == "lmChatGoogleGemini" else p("model", default_model)))
        if not self.model or self.model == "undefined":
            raise ModelError(f"no model selected on '{spec.name}'")
        self.options: dict[str, Any] = to_json_value(p("options", {}) or {})
        self.cred: dict[str, str] = ctx.credential(spec.credentials[0]) if spec.credentials else {}
        if self.kind == "lmChatAzureOpenAi":
            if p("authentication", "azureOpenAiApi") not in ("azureOpenAiApi", "apiKey"):
                raise Unsupported("Azure OpenAI Entra ID (OAuth2) authentication")
            if p("modelFamily", "openai") != "openai":
                raise Unsupported(f"Azure model family '{p('modelFamily')}'")
            if truthy(p("responsesApiEnabled", False)) or (self.options.get("extraBody") not in (None, "", "{}")):
                raise Unsupported("Azure OpenAI Responses API / extra body")
        # lmChatOpenAi 1.3+: "Use Responses API" defaults to on.
        self.responses = self.kind == "lmChatOpenAi" and spec.version >= 1.3 and truthy(p("responsesApiEnabled", True))
        if self.kind == "lmChatOpenAi" and p("builtInTools", None):
            raise Unsupported("OpenAI chat model built-in tools (web search, file search, code interpreter)")

    def _opt(self, *names: str) -> Any:
        for n in names:
            if n in self.options and self.options[n] is not None:
                return self.options[n]
        return None

    @property
    def timeout(self) -> float:
        t = self._opt("timeout")
        return float(t) / 1000 if t else 360.0

    async def chat(self, messages: list[Message], tools: Optional[list[dict]] = None, json_mode: bool = False,
                   force_tool: bool = False) -> Message:
        """Returns `{"content": str, "tool_calls": [{"id", "name", "args"}]}`.
        `force_tool`: require a tool call (AI Agent 3.x "Force Tool Call on First Iteration")."""
        self.force_tool = bool(force_tool and tools)
        retries = int(self._opt("maxRetries") or 2)
        last: Exception | None = None
        for _ in range(retries + 1):
            try:
                if self.kind == "lmChatAnthropic":
                    return await self._anthropic(messages, tools)
                if self.kind == "lmChatGoogleGemini":
                    return await self._gemini(messages, tools, json_mode)
                if self.responses:
                    return await self._openai_responses(messages, tools, json_mode)
                return await self._openai(messages, tools, json_mode)
            except httpx.TransportError as e:
                last = e
        raise ModelError(f"model request failed: {last}")

    # --- OpenAI-compatible ---------------------------------------------------
    async def _openai(self, messages: list[Message], tools: Optional[list[dict]], json_mode: bool) -> Message:
        headers = {"Content-Type": "application/json"}
        if self.kind == "lmChatAzureOpenAi":
            resource = self.cred.get("resourcename", "")
            version = self.cred.get("apiversion", "2024-08-01-preview")
            url = f"https://{resource}.openai.azure.com/openai/deployments/{self.model}/chat/completions?api-version={version}"
            headers["api-key"] = self.cred.get("apikey", "")
        else:
            field, default = OPENAI_COMPAT.get(self.kind, ("url", "https://api.openai.com/v1"))
            base = (self._opt("baseURL") or self.cred.get(field) or default).rstrip("/")
            if self.kind == "lmChatOllama":
                base += "/v1"
            url = base + "/chat/completions"
            if self.cred.get("apikey"):
                headers["Authorization"] = f"Bearer {self.cred['apikey']}"
        body: dict[str, Any] = {"model": self.model, "messages": [_to_openai(m) for m in messages]}
        for src, dst in (("temperature", "temperature"), ("topP", "top_p"), ("frequencyPenalty", "frequency_penalty"),
                         ("presencePenalty", "presence_penalty"), ("maxTokens", "max_tokens")):
            v = self._opt(src)
            if v is not None and not (src == "maxTokens" and v == -1):
                body[dst] = v
        if json_mode or self._opt("responseFormat") == "json_object":
            body["response_format"] = {"type": "json_object"}
        if tools:
            body["tools"] = [{"type": "function", "function": t} for t in tools]
            if self.force_tool:
                body["tool_choice"] = "required"
        async with _client(self.ctx, self.spec.id) as c:
            r = await c.post(url, json=body, headers=headers, timeout=self.timeout)
        if r.status_code >= 400:
            raise ModelError(f"{self.kind} API error {r.status_code}: {r.text[:500]}")
        msg = (r.json().get("choices") or [{}])[0].get("message") or {}
        calls = [{"id": tc.get("id", ""), "name": tc["function"]["name"], "args": _loads(tc["function"].get("arguments") or "{}")}
                 for tc in msg.get("tool_calls") or []]
        return {"content": msg.get("content") or "", "tool_calls": calls, "raw": r.json()}

    # --- OpenAI Responses API (lmChatOpenAi 1.3+ default) ----------------------
    async def _openai_responses(self, messages: list[Message], tools: Optional[list[dict]], json_mode: bool) -> Message:
        base = (self._opt("baseURL") or self.cred.get("url") or "https://api.openai.com/v1").rstrip("/")
        headers = {"Content-Type": "application/json", "Authorization": f"Bearer {self.cred.get('apikey', '')}"}
        items: list[dict] = []
        instructions = "\n\n".join(m["content"] for m in messages if m["role"] == "system")
        for m in messages:
            if m["role"] == "system":
                continue
            if m["role"] == "tool":
                items.append({"type": "function_call_output", "call_id": m["tool_call_id"], "output": m["content"]})
            elif m["role"] == "assistant" and m.get("tool_calls"):
                if m.get("content"):
                    items.append({"role": "assistant", "content": m["content"]})
                items += [{"type": "function_call", "call_id": t["id"], "name": t["name"], "arguments": json.dumps(t["args"])}
                          for t in m["tool_calls"]]
            else:
                items.append({"role": m["role"], "content": m["content"]})
        body: dict[str, Any] = {"model": self.model, "input": items}
        if instructions:
            body["instructions"] = instructions
        for src, dst in (("temperature", "temperature"), ("topP", "top_p"), ("maxTokens", "max_output_tokens")):
            v = self._opt(src)
            if v is not None and not (src == "maxTokens" and v == -1):
                body[dst] = v
        if json_mode:
            body["text"] = {"format": {"type": "json_object"}}
        if tools:
            body["tools"] = [{"type": "function", "name": t["name"], "description": t["description"], "parameters": t["parameters"]}
                             for t in tools]
            if self.force_tool:
                body["tool_choice"] = "required"
        async with _client(self.ctx, self.spec.id) as c:
            r = await c.post(base + "/responses", json=body, headers=headers, timeout=self.timeout)
        if r.status_code >= 400:
            raise ModelError(f"lmChatOpenAi API error {r.status_code}: {r.text[:500]}")
        data = r.json()
        text, calls = "", []
        for o in data.get("output") or []:
            if o.get("type") == "message":
                text += "".join(c.get("text", "") for c in o.get("content") or [] if c.get("type") == "output_text")
            elif o.get("type") == "function_call":
                calls.append({"id": o.get("call_id", ""), "name": o["name"], "args": _loads(o.get("arguments") or "{}")})
        return {"content": text, "tool_calls": calls, "raw": data}

    # --- Anthropic -------------------------------------------------------------
    async def _anthropic(self, messages: list[Message], tools: Optional[list[dict]]) -> Message:
        system = "\n\n".join(m["content"] for m in messages if m["role"] == "system")
        conv: list[dict] = []
        for m in messages:
            if m["role"] == "system":
                continue
            if m["role"] == "tool":
                block = {"type": "tool_result", "tool_use_id": m["tool_call_id"], "content": m["content"]}
                if conv and conv[-1]["role"] == "user" and isinstance(conv[-1]["content"], list):
                    conv[-1]["content"].append(block)
                else:
                    conv.append({"role": "user", "content": [block]})
            elif m["role"] == "assistant" and m.get("tool_calls"):
                content: list[dict] = [{"type": "text", "text": m["content"]}] if m.get("content") else []
                content += [{"type": "tool_use", "id": t["id"], "name": t["name"], "input": t["args"]} for t in m["tool_calls"]]
                conv.append({"role": "assistant", "content": content})
            else:
                conv.append({"role": m["role"], "content": m["content"]})
        body: dict[str, Any] = {"model": self.model, "max_tokens": int(self._opt("maxTokensToSample", "maxTokens") or 4096),
                                "messages": conv}
        if system:
            body["system"] = system
        for src, dst in (("temperature", "temperature"), ("topK", "top_k"), ("topP", "top_p")):
            v = self._opt(src)
            if v is not None and v != -1:
                body[dst] = v
        if tools:
            body["tools"] = [{"name": t["name"], "description": t["description"], "input_schema": t["parameters"]} for t in tools]
            if self.force_tool:
                body["tool_choice"] = {"type": "any"}
        self._anthropic_thinking(body)
        base = (self.cred.get("url") or "https://api.anthropic.com").rstrip("/")
        headers = {"x-api-key": self.cred.get("apikey", ""), "anthropic-version": "2023-06-01", "Content-Type": "application/json"}
        async with _client(self.ctx, self.spec.id) as c:
            r = await c.post(base + "/v1/messages", json=body, headers=headers, timeout=self.timeout)
        if r.status_code >= 400:
            raise ModelError(f"Anthropic API error {r.status_code}: {r.text[:500]}")
        data = r.json()
        text = "".join(b.get("text", "") for b in data.get("content") or [] if b.get("type") == "text")
        calls = [{"id": b["id"], "name": b["name"], "args": b.get("input") or {}} for b in data.get("content") or [] if b.get("type") == "tool_use"]
        return {"content": text, "tool_calls": calls, "raw": data}

    def _anthropic_thinking(self, body: dict) -> None:
        """Extended thinking, per lmChatAnthropic version (n8n 2.50.11 LmChatAnthropic.node.ts).
        Nothing is sent unless set, so the model's own default applies."""
        if self.spec.version >= 1.5:
            mode = self._opt("thinkingMode")
            if mode == "disabled":
                body["thinking"] = {"type": "disabled"}
            elif mode == "adaptive":
                body["thinking"] = {"type": "adaptive"}
                body["output_config"] = {"effort": self._opt("effort") or "medium"}
                for k in ("top_k", "top_p", "temperature"):
                    body.pop(k, None)
            elif mode == "manual":
                if self.model.startswith("claude-opus-4-7"):
                    raise ModelError(f"Manual thinking mode is not supported on {self.model}")
                body["thinking"] = {"type": "enabled", "budget_tokens": int(self._opt("thinkingBudget") or 1024)}
        else:
            t = self._opt("thinking")
            if t is False:
                body["thinking"] = {"type": "disabled"}
            elif t is True:
                body["thinking"] = {"type": "enabled", "budget_tokens": int(self._opt("thinkingBudget") or 1024)}

    # --- Google Gemini ---------------------------------------------------------
    async def _gemini(self, messages: list[Message], tools: Optional[list[dict]], json_mode: bool) -> Message:
        system = "\n\n".join(m["content"] for m in messages if m["role"] == "system")
        contents: list[dict] = []
        for m in messages:
            if m["role"] == "system":
                continue
            if m["role"] == "tool":
                contents.append({"role": "user", "parts": [{"functionResponse": {"name": m["name"], "response": {"content": m["content"]}}}]})
            elif m["role"] == "assistant":
                parts: list[dict] = [{"text": m["content"]}] if m.get("content") else []
                parts += [{"functionCall": {"name": t["name"], "args": t["args"]}} for t in m.get("tool_calls") or []]
                contents.append({"role": "model", "parts": parts or [{"text": ""}]})
            else:
                contents.append({"role": "user", "parts": [{"text": m["content"]}]})
        body: dict[str, Any] = {"contents": contents}
        if system:
            body["systemInstruction"] = {"parts": [{"text": system}]}
        gen: dict[str, Any] = {}
        for src, dst in (("temperature", "temperature"), ("topK", "topK"), ("topP", "topP"), ("maxOutputTokens", "maxOutputTokens")):
            v = self._opt(src)
            if v is not None:
                gen[dst] = v
        if json_mode:
            gen["responseMimeType"] = "application/json"
        if gen:
            body["generationConfig"] = gen
        if tools:
            body["tools"] = [{"functionDeclarations": tools}]
            if getattr(self, "force_tool", False):
                body["toolConfig"] = {"functionCallingConfig": {"mode": "ANY"}}
        host = (self.cred.get("host") or "https://generativelanguage.googleapis.com").rstrip("/")
        model = self.model if self.model.startswith("models/") else "models/" + self.model
        async with _client(self.ctx, self.spec.id) as c:
            r = await c.post(f"{host}/v1beta/{model}:generateContent", json=body,
                             headers={"x-goog-api-key": self.cred.get("apikey", "")}, timeout=self.timeout)
        if r.status_code >= 400:
            raise ModelError(f"Gemini API error {r.status_code}: {r.text[:500]}")
        data = r.json()
        parts = (((data.get("candidates") or [{}])[0].get("content") or {}).get("parts")) or []
        text = "".join(p.get("text", "") for p in parts)
        calls = [{"id": f"call_{n}", "name": p["functionCall"]["name"], "args": p["functionCall"].get("args") or {}}
                 for n, p in enumerate(parts) if "functionCall" in p]
        return {"content": text, "tool_calls": calls, "raw": data}


def _to_openai(m: Message) -> dict:
    if m["role"] == "tool":
        return {"role": "tool", "tool_call_id": m["tool_call_id"], "content": m["content"]}
    if m["role"] == "assistant" and m.get("tool_calls"):
        return {"role": "assistant", "content": m.get("content") or None,
                "tool_calls": [{"id": t["id"], "type": "function", "function": {"name": t["name"], "arguments": json.dumps(t["args"])}}
                               for t in m["tool_calls"]]}
    return {"role": m["role"], "content": m["content"]}


def _loads(s: str) -> Any:
    try:
        return json.loads(s)
    except ValueError:
        return {"input": s}


def models(ctx: NodeContext, item: Optional[Item], i: int, spec: Optional[NodeSpec] = None) -> list[ChatModel]:
    subs = ctx.attached("ai_languageModel", spec)
    if not subs:
        raise JSError(f"'{(spec or ctx.spec).name}' has no chat model connected")
    return [ChatModel(ctx, s, item, i) for s in subs]


async def chat_with_fallback(ctx: NodeContext, ms: list[ChatModel], messages: list[Message], tools: Optional[list[dict]] = None,
                             json_mode: bool = False, force_tool: bool = False) -> Message:
    err: Exception | None = None
    for m in ms:  # the second model is n8n's optional fallback model
        try:
            return await m.chat(messages, tools, json_mode, force_tool)
        except ModelError as e:
            err = e
    raise err or ModelError("no model")


# ----------------------------------------------------------------------------- memory

_MEMORY: dict[tuple[str, str], list[Message]] = {}


class Memory:
    """Simple Memory (window buffer): the last `k` exchanges, kept in process memory."""

    def __init__(self, ctx: NodeContext, spec: NodeSpec, item: Optional[Item], i: int) -> None:
        mode = sub_param(ctx, spec, "sessionIdType", item, i, "fromInput" if spec.version >= 1.2 else "customKey")
        if mode == "customKey":
            key = sub_param(ctx, spec, "sessionKey", item, i, "chat_history")
        else:
            key = (item.json if item else {}).get("sessionId")
            if key in (None, U, ""):
                raise JSError("No session ID found (expected 'sessionId' in the input; or set a custom session key)")
            if spec.version >= 1.4:
                # 1.4+: a session from the Chat Trigger is scoped per memory node
                key = f"{to_str(key)}__{re.sub(r'[^A-Za-z0-9_-]', '_', spec.name)}"
        self.key = ("", to_str(key)) if spec.version >= 1.4 else (spec.id, to_str(key))
        self.k = int(sub_param(ctx, spec, "contextWindowLength", item, i, 5))

    def load(self) -> list[Message]:
        msgs = _MEMORY.get(self.key, [])
        return msgs[-2 * self.k:] if self.k > 0 else []

    def save(self, user: str, assistant: str) -> None:
        _MEMORY.setdefault(self.key, []).extend([{"role": "user", "content": user}, {"role": "assistant", "content": assistant}])


def memory_of(ctx: NodeContext, item: Optional[Item], i: int) -> Optional[Memory]:
    subs = ctx.attached("ai_memory")
    return Memory(ctx, subs[0], item, i) if subs else None


# ----------------------------------------------------------------------------- output parsers


def _schema_from_example(v: Any) -> dict:
    if isinstance(v, dict):
        return {"type": "object", "properties": {k: _schema_from_example(x) for k, x in v.items()}, "required": list(v)}
    if isinstance(v, list):
        return {"type": "array", "items": _schema_from_example(v[0]) if v else {}}
    if isinstance(v, bool):
        return {"type": "boolean"}
    if isinstance(v, (int, float)):
        return {"type": "number"}
    return {"type": "string"}


def _extract_json(text: str) -> Any:
    m = re.search(r"```(?:json)?\s*(.*?)```", text, re.S)
    s = (m.group(1) if m else text).strip()
    try:
        return json.loads(s)
    except ValueError:
        start = min([x for x in (s.find("{"), s.find("[")) if x >= 0], default=-1)
        if start >= 0:
            end = max(s.rfind("}"), s.rfind("]"))
            return json.loads(s[start:end + 1])
        raise


class Parser:
    def __init__(self, ctx: NodeContext, spec: NodeSpec, item: Optional[Item], i: int) -> None:
        self.ctx, self.spec, self.item, self.i, self.kind = ctx, spec, item, i, _short(spec)
        p = lambda path, d=None: sub_param(ctx, spec, path, item, i, d)  # noqa: E731
        if self.kind == "outputParserStructured":
            stype = p("schemaType", "fromJson" if spec.version >= 1.2 else "manual")
            if stype == "fromJson":
                example = p("jsonSchemaExample", '{"state": "California", "cities": ["Los Angeles", "San Francisco"]}')
                self.schema = _schema_from_example(json.loads(example) if isinstance(example, str) else example)
            else:
                raw = p("inputSchema", None) or p("jsonSchema", "{}")
                self.schema = json.loads(raw) if isinstance(raw, str) else raw
        elif self.kind == "outputParserItemList":
            self.count = int(p("options.numberOfItems", -1) or -1)
            self.sep = to_str(p("options.separator", "\\n")).replace("\\n", "\n")
        elif self.kind == "outputParserAutofixing":
            inner = ctx.attached("ai_outputParser", spec)
            if not inner:
                raise JSError(f"'{spec.name}' needs an output parser connected")
            self.inner = Parser(ctx, inner[0], item, i)
            self.models = models(ctx, item, i, spec)
        else:
            raise Unsupported(f"output parser {self.kind}")

    def instructions(self) -> str:
        if self.kind == "outputParserAutofixing":
            return self.inner.instructions()
        if self.kind == "outputParserItemList":
            n = f"exactly {self.count} " if self.count > 0 else ""
            return f"Your response should be a list of {n}items separated by {json.dumps(self.sep)} (for example: \"foo{self.sep}bar\")"
        return ("You must format your output as a JSON value that adheres to the JSON Schema below. Respond only with the JSON "
                "value, without any other text.\n```json\n" + json.dumps(self.schema) + "\n```")

    async def parse(self, text: str) -> Any:
        if self.kind == "outputParserAutofixing":
            try:
                return await self.inner.parse(text)
            except (ValueError, JSError) as e:
                fixed = await chat_with_fallback(self.ctx, self.models, [
                    {"role": "user", "content": f"Instructions:\n{self.inner.instructions()}\n\nCompletion:\n{text}\n\n"
                                                f"Above, the completion did not satisfy the constraints given in the instructions.\n"
                                                f"Error:\n{e}\n\nPlease try again. Respond only with an answer that satisfies "
                                                f"the constraints laid out in the instructions:"}])
                return await self.inner.parse(fixed["content"])
        if self.kind == "outputParserItemList":
            parts = [s.strip() for s in text.strip().split(self.sep) if s.strip()]
            return parts[: self.count] if self.count > 0 else parts
        try:
            value = _extract_json(text)
        except ValueError as e:
            raise JSError(f"Model output doesn't fit required format: {text[:200]}") from e
        _check_schema(value, self.schema)
        return value


def _check_schema(v: Any, schema: dict, path: str = "") -> None:
    t = schema.get("type")
    ok = {"object": isinstance(v, dict), "array": isinstance(v, list), "string": isinstance(v, str),
          "number": isinstance(v, (int, float)) and not isinstance(v, bool), "integer": isinstance(v, int) and not isinstance(v, bool),
          "boolean": isinstance(v, bool), "null": v is None}.get(t, True) if t else True
    if not ok:
        raise JSError(f"Model output doesn't fit required format: {path or 'value'} should be {t}")
    if isinstance(v, dict):
        for k in schema.get("required") or []:
            if k not in v:
                raise JSError(f"Model output doesn't fit required format: missing '{path + k}'")
        for k, s in (schema.get("properties") or {}).items():
            if k in v:
                _check_schema(v[k], s, f"{path}{k}.")
    if isinstance(v, list) and isinstance(schema.get("items"), dict) and schema["items"]:
        for n, x in enumerate(v):
            _check_schema(x, schema["items"], f"{path}[{n}].")


def parser_of(ctx: NodeContext, item: Optional[Item], i: int, params: dict) -> Optional[Parser]:
    subs = ctx.attached("ai_outputParser")
    wanted = truthy(ctx.param(params, "hasOutputParser", item, i, bool(subs)))
    if wanted and not subs:
        raise JSError("an output parser is required but none is connected")
    return Parser(ctx, subs[0], item, i) if wanted and subs else None


# ----------------------------------------------------------------------------- tools

_OPS = {ast.Add: operator.add, ast.Sub: operator.sub, ast.Mult: operator.mul, ast.Div: operator.truediv,
        ast.Pow: operator.pow, ast.Mod: operator.mod, ast.FloorDiv: operator.floordiv, ast.USub: operator.neg, ast.UAdd: operator.pos}


def calculate(expr: str) -> float:
    """Arithmetic only (+ - * / ** % //, parentheses, numbers); nothing else is evaluated."""
    def ev(n: ast.AST) -> Any:
        if isinstance(n, ast.Expression):
            return ev(n.body)
        if isinstance(n, ast.Constant) and isinstance(n.value, (int, float)) and not isinstance(n.value, bool):
            return n.value
        if isinstance(n, ast.BinOp) and type(n.op) in _OPS:
            right = ev(n.right)
            if isinstance(n.op, ast.Pow) and abs(right) > 1000:
                raise ValueError("exponent too large")
            return _OPS[type(n.op)](ev(n.left), right)
        if isinstance(n, ast.UnaryOp) and type(n.op) in _OPS:
            return _OPS[type(n.op)](ev(n.operand))
        raise ValueError("unsupported expression")
    return ev(ast.parse(expr.replace("^", "**"), mode="eval"))


def _tool_name(spec: NodeSpec) -> str:
    return re.sub(r"[^a-zA-Z0-9_-]", "_", spec.name)[:64]


class Tool:
    def __init__(self, ctx: NodeContext, spec: NodeSpec, item: Optional[Item], i: int) -> None:
        self.ctx, self.spec, self.kind, self.name = ctx, spec, _short(spec), _tool_name(spec)
        desc = {
            "toolCalculator": "Useful for getting the result of a math expression. The input to this tool should be a valid "
                              "mathematical expression that could be executed by a simple calculator.",
            "toolThink": "Use the tool to think about something. It will not obtain new information or change anything, but "
                         "just append the thought to the log. Use it when complex reasoning or some cache memory is needed.",
            "toolWikipedia": "A tool for interacting with and fetching data from the Wikipedia API. The input should always be a string query.",
        }.get(self.kind)
        if desc is None:
            raise Unsupported(f"AI tool {self.kind}")
        custom = sub_param(ctx, spec, "toolDescription", item, i, None) if spec.params and "toolDescription" in spec.params else None
        self.description = to_str(custom) if custom else desc
        arg = "thought" if self.kind == "toolThink" else "input"
        self.parameters = {"type": "object", "properties": {arg: {"type": "string"}}, "required": [arg]}

    def schema(self) -> dict:
        return {"name": self.name, "description": self.description, "parameters": self.parameters}

    async def call(self, args: Any) -> str:
        value = next(iter(args.values()), "") if isinstance(args, dict) else args
        value = to_str(value)
        if self.kind == "toolCalculator":
            try:
                r = calculate(value)
            except (ValueError, SyntaxError, ZeroDivisionError, OverflowError) as e:
                return f"Error: {e}"
            return str(int(r)) if isinstance(r, float) and r.is_integer() else str(r)
        if self.kind == "toolThink":
            return value
        # Wikipedia: search, then the first result's intro extract.
        async with _client(self.ctx, self.spec.id) as c:
            r = await c.get("https://en.wikipedia.org/w/api.php", params={
                "action": "query", "list": "search", "srsearch": value, "format": "json", "srlimit": 3}, timeout=60)
            hits = (r.json().get("query") or {}).get("search") or []
            if not hits:
                return "No good Wikipedia Search Result was found"
            out = []
            for h in hits:
                e = await c.get("https://en.wikipedia.org/w/api.php", params={
                    "action": "query", "prop": "extracts", "exintro": 1, "explaintext": 1, "titles": h["title"], "format": "json"}, timeout=60)
                pages = (e.json().get("query") or {}).get("pages") or {}
                extract = next(iter(pages.values()), {}).get("extract", "")
                out.append(f"Page: {h['title']}\nSummary: {extract}")
            return "\n\n".join(out)[:4000]


# ----------------------------------------------------------------------------- root nodes


def _prompt(ctx: NodeContext, params: dict, it: Item, i: int, version: float) -> str:
    mode = ctx.param(params, "promptType", it, i, "auto")
    if mode == "define":
        text = ctx.param(params, "text", it, i, "")
    elif mode == "guardrails":
        text = it.json.get("guardrailsInput")
    else:
        text = it.json.get("chatInput")
    if text in (None, U, ""):
        raise JSError("No prompt specified" + ("" if mode == "define" else
                      " (expected 'chatInput' from a Chat Trigger; or set the prompt source to 'Define below')"))
    return to_str(text)


async def agent(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    out: list[Item] = []
    for i, it in enumerate(inputs[0]):
        agent_type = ctx.param(params, "agent", it, i, "toolsAgent")
        if agent_type not in ("toolsAgent", "conversationalAgent", "openAiFunctionsAgent"):
            raise Unsupported(f"AI Agent type '{agent_type}'")
        text = _prompt(ctx, params, it, i, version)
        opts = params.get("options") or {}
        system = to_str(ctx.resolve(opts.get("systemMessage", "You are a helpful assistant"), it, i))
        max_iter = int(ctx.resolve(opts.get("maxIterations", 10), it, i))
        ms = models(ctx, it, i)
        mem = memory_of(ctx, it, i)
        parser = parser_of(ctx, it, i, params)
        tools = [Tool(ctx, s, it, i) for s in ctx.attached("ai_tool")]
        if parser:
            system += "\n\n" + parser.instructions()
        messages: list[Message] = [{"role": "system", "content": system}]
        if mem:
            messages += mem.load()
        messages.append({"role": "user", "content": text})
        steps: list[dict] = []
        answer = ""
        force = version >= 3 and truthy(ctx.resolve(opts.get("forceToolCallOnFirstIteration", False), it, i))
        for n_iter in range(max_iter):
            reply = await chat_with_fallback(ctx, ms, messages, [t.schema() for t in tools] or None, force_tool=force and n_iter == 0)
            if not reply["tool_calls"]:
                answer = reply["content"]
                break
            messages.append({"role": "assistant", "content": reply["content"], "tool_calls": reply["tool_calls"]})
            for call in reply["tool_calls"]:
                tool = next((t for t in tools if t.name == call["name"]), None)
                result = await tool.call(call["args"]) if tool else f"Error: unknown tool {call['name']}"
                steps.append({"action": {"tool": call["name"], "toolInput": call["args"]}, "observation": result})
                messages.append({"role": "tool", "tool_call_id": call["id"], "name": call["name"], "content": result})
        else:
            if version >= 3:
                raise JSError(f"Max iterations ({max_iter}) reached. The agent could not complete the task within the allowed number of iterations.")
            answer = "Agent stopped due to max iterations."  # LangChain AgentExecutor (agent 1.x/2.x) returns this as output
        if mem:
            mem.save(text, answer)
        data: dict[str, Any] = {"output": await parser.parse(answer) if parser else answer}
        if truthy(ctx.resolve(opts.get("returnIntermediateSteps", False), it, i)):
            data["intermediateSteps"] = steps
        out.append(ctx.new_item(data, it))
    return [out]


_ROLE = {"SystemMessagePromptTemplate": "system", "AIMessagePromptTemplate": "assistant", "HumanMessagePromptTemplate": "user"}


async def chain_llm(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    out: list[Item] = []
    for i, it in enumerate(inputs[0]):
        text = _prompt(ctx, params, it, i, version)
        messages: list[Message] = []
        for m in ((params.get("messages") or {}).get("messageValues") or []):
            role = _ROLE.get(ctx.resolve(m.get("type", "SystemMessagePromptTemplate"), it, i))
            if role is None or ctx.resolve(m.get("messageType", "text"), it, i) != "text":
                raise Unsupported("Basic LLM Chain image messages")
            messages.append({"role": role, "content": to_str(ctx.resolve(m.get("message", ""), it, i))})
        parser = parser_of(ctx, it, i, params)
        if parser:
            text += "\n\n" + parser.instructions()
        messages.append({"role": "user", "content": text})
        reply = await chat_with_fallback(ctx, models(ctx, it, i), messages)
        data = {"output": await parser.parse(reply["content"])} if parser else {"text": reply["content"]}
        out.append(ctx.new_item(data, it))
    return [out]


async def openai(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    """OpenAI node: Text → Message a Model (1.x, Chat Completions) or Text → Response
    (2.x, Responses API). Other resources are reported as unsupported."""
    if version >= 2:
        return await _openai_v2(ctx, inputs, params, version)
    out: list[Item] = []
    async with _client(ctx, ctx.spec.id) as c:
        for i, it in enumerate(inputs[0]):
            resource = ctx.param(params, "resource", it, i, "text")
            op = ctx.param(params, "operation", it, i, "message")
            if resource != "text" or op != "message":
                raise Unsupported(f"OpenAI node {resource}/{op}")
            cred = ctx.credential(ctx.spec.credentials[0]) if ctx.spec.credentials else {}
            model = to_str(_rl(ctx.param(params, "modelId", it, i, "gpt-4o-mini")))
            messages = [{"role": to_str(ctx.resolve(m.get("role", "user"), it, i)), "content": to_str(ctx.resolve(m.get("content", ""), it, i))}
                        for m in ((params.get("messages") or {}).get("values") or [])]
            opts = to_json_value(ctx.param(params, "options", it, i, {}) or {})
            body: dict[str, Any] = {"model": model, "messages": messages}
            for src, dst in (("temperature", "temperature"), ("topP", "top_p"), ("maxTokens", "max_tokens"),
                             ("frequencyPenalty", "frequency_penalty"), ("presencePenalty", "presence_penalty")):
                if opts.get(src) is not None:
                    body[dst] = opts[src]
            json_out = truthy(ctx.param(params, "jsonOutput", it, i, False))
            if json_out:
                body["response_format"] = {"type": "json_object"}
            if ctx.attached("ai_tool"):
                raise Unsupported("OpenAI node with tools")
            base = (cred.get("url") or "https://api.openai.com/v1").rstrip("/")
            r = await c.post(base + "/chat/completions", json=body, headers={"Authorization": f"Bearer {cred.get('apikey', '')}"},
                             timeout=float(opts.get("timeout") or 300000) / 1000)
            if r.status_code >= 400:
                raise ModelError(f"OpenAI API error {r.status_code}: {r.text[:500]}")
            data = r.json()
            choice = (data.get("choices") or [{}])[0]
            if json_out and isinstance((choice.get("message") or {}).get("content"), str):
                try:
                    choice["message"]["content"] = json.loads(choice["message"]["content"])
                except ValueError:
                    pass
            simplify = truthy(ctx.param(params, "simplify", it, i, True))
            out.append(ctx.new_item(choice if simplify else data, it))
    return [out]


_V2_OPTIONS = {"instructions", "maxTokens", "temperature", "topP", "store", "parallelToolCalls", "previousResponseId",
               "conversationId", "serviceTier", "textFormat", "maxToolsIterations", "maxToolCalls", "promptCacheKey",
               "safetyIdentifier", "topLogprobs", "truncation", "reasoning", "metadata", "include"}


async def _openai_v2(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    """n8n 2.50.11 vendors/OpenAi/v2/actions/text/response.operation.ts (text messages only)."""
    out: list[Item] = []
    async with _client(ctx, ctx.spec.id) as c:
        for i, it in enumerate(inputs[0]):
            resource = ctx.param(params, "resource", it, i, "text")
            op = ctx.param(params, "operation", it, i, "response")
            if resource != "text" or op != "response":
                raise Unsupported(f"OpenAI node {resource}/{op}")
            if ctx.attached("ai_tool") and ctx.param(params, "hideTools", it, i, "") != "hide":
                raise Unsupported("OpenAI node with tools")
            if ctx.param(params, "builtInTools", it, i, {}):
                raise Unsupported("OpenAI built-in tools (web search, file search, code interpreter)")
            msgs = ctx.param(params, "responses.values", it, i, []) or []
            if not any((m.get("type") in (None, "text")) and isinstance(m.get("content"), str) and m["content"].strip() for m in msgs):
                raise JSError("A non-empty prompt is required.")
            items = []
            for m in msgs:
                if m.get("type", "text") != "text":
                    raise Unsupported(f"OpenAI message type '{m.get('type')}'")
                role = m.get("role", "user")
                part = "output_text" if role == "assistant" else "input_text"
                content = {"type": part, "text": to_str(m.get("content", ""))}
                if part == "output_text":
                    content["annotations"] = []
                items.append({"role": role, "content": [content]})
            opts = to_json_value(ctx.param(params, "options", it, i, {}) or {})
            extra = set(opts) - _V2_OPTIONS
            if extra or (opts.get("backgroundMode") or {}).get("values", {}).get("enabled"):
                raise Unsupported(f"OpenAI options {sorted(extra) or ['backgroundMode']}")
            body: dict[str, Any] = {"model": to_str(_rl(ctx.param(params, "modelId", it, i, ""))), "input": items,
                                    "parallel_tool_calls": opts.get("parallelToolCalls", True), "store": opts.get("store", True),
                                    "background": False}
            for src, dst in (("instructions", "instructions"), ("maxTokens", "max_output_tokens"), ("previousResponseId", "previous_response_id"),
                             ("promptCacheKey", "prompt_cache_key"), ("safetyIdentifier", "safety_identifier"), ("serviceTier", "service_tier"),
                             ("temperature", "temperature"), ("topP", "top_p"), ("topLogprobs", "top_logprobs"), ("maxToolCalls", "max_tool_calls")):
                if opts.get(src) not in (None, ""):
                    body[dst] = opts[src]
            if "truncation" in opts:
                body["truncation"] = "auto" if opts["truncation"] else "disabled"
            if opts.get("conversationId"):
                body["conversation"] = opts["conversationId"]
            if opts.get("include"):
                body["include"] = opts["include"]
            if opts.get("metadata"):
                body["metadata"] = json.loads(opts["metadata"]) if isinstance(opts["metadata"], str) else opts["metadata"]
            if opts.get("reasoning"):
                r_ = (opts["reasoning"] or {}).get("reasoningOptions") or {}
                body["reasoning"] = {k: v for k, v in {"effort": r_.get("effort"),
                                     "summary": r_.get("summary") if r_.get("summary") not in (None, "none") else None}.items() if v not in (None, "")}
            tf = ((opts.get("textFormat") or {}).get("textOptions")) if opts.get("textFormat") else None
            if tf is not None:
                cfg: dict[str, Any] = {}
                if tf.get("verbosity"):
                    cfg["verbosity"] = tf["verbosity"]
                if tf.get("type") == "json_schema":
                    schema = json.loads(tf["schema"]) if isinstance(tf.get("schema"), str) else tf.get("schema")
                    cfg["format"] = {k: v for k, v in {"type": "json_schema", "name": tf.get("name"), "schema": schema}.items() if v not in (None, "")}
                elif tf.get("type") == "json_object":
                    cfg["format"] = {"type": "json_object"}
                    body["input"] = [{"role": "system", "content": [{"type": "input_text",
                                      "text": "You are a helpful assistant designed to output JSON."}]}] + body["input"]
                elif tf.get("type") == "text":
                    cfg["format"] = {"type": "text"}
                body["text"] = cfg
            cred = ctx.credential(ctx.spec.credentials[0]) if ctx.spec.credentials else {}
            base = (cred.get("url") or "https://api.openai.com/v1").rstrip("/")
            r = await c.post(base + "/responses", json=body, headers={"Authorization": f"Bearer {cred.get('apikey', '')}"}, timeout=300)
            if r.status_code >= 400:
                raise ModelError(f"OpenAI API error {r.status_code}: {r.text[:500]}")
            data = r.json()
            fmt = ((body.get("text") or {}).get("format") or {}).get("type")
            if fmt in ("json_object", "json_schema"):
                try:
                    for o in data.get("output") or []:
                        for part in (o.get("content") or []) if o.get("type") == "message" else []:
                            if part.get("type") == "output_text":
                                part["text"] = json.loads(part["text"])
                except ValueError:
                    pass  # n8n ignores parse failures
            if truthy(ctx.param(params, "simplify", it, i, True)):
                out.append(ctx.new_item({"output": [o for o in data.get("output") or [] if o.get("type") == "message"]}, it))
            else:
                out.append(ctx.new_item(data, it))
    return [out]


_EXTRACT_SYSTEM = ("You are an expert extraction algorithm.\nOnly extract relevant information from the text.\n"
                   "If you do not know the value of an attribute asked to extract, you may omit the attribute's value.")


async def information_extractor(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    out: list[Item] = []
    for i, it in enumerate(inputs[0]):
        text = to_str(ctx.param(params, "text", it, i, ""))
        stype = ctx.param(params, "schemaType", it, i, "fromAttributes")
        if stype == "fromAttributes":
            attrs = ctx.param(params, "attributes.attributes", it, i, []) or []
            types = {"string": "string", "number": "number", "boolean": "boolean", "date": "string"}
            schema = {"type": "object",
                      "properties": {a["name"]: {"type": types.get(a.get("type", "string"), "string"), "description": a.get("description", "")}
                                     for a in attrs},
                      "required": [a["name"] for a in attrs if a.get("required")]}
        elif stype == "fromJson":
            ex = ctx.param(params, "jsonSchemaExample", it, i, "{}")
            schema = _schema_from_example(json.loads(ex) if isinstance(ex, str) else ex)
        else:
            raw = ctx.param(params, "inputSchema", it, i, "{}")
            schema = json.loads(raw) if isinstance(raw, str) else raw
        system = to_str(ctx.param(params, "options.systemPromptTemplate", it, i, _EXTRACT_SYSTEM))
        messages = [{"role": "system", "content": system + "\n\nRespond only with a JSON object that adheres to this JSON Schema:\n"
                                                           + json.dumps(schema)},
                    {"role": "user", "content": text}]
        reply = await chat_with_fallback(ctx, models(ctx, it, i), messages, json_mode=True)
        try:
            value = _extract_json(reply["content"])
        except ValueError as e:
            raise JSError(f"Failed to parse the model output: {reply['content'][:200]}") from e
        _check_schema(value, schema)
        out.append(ctx.new_item({"output": value}, it))
    return [out]


_CLASSIFY_SYSTEM = ("Please classify the text provided by the user into one of the following categories: {categories}, and use "
                    "the provided formatting instructions below. Don't explain, and only output the json.")


async def text_classifier(ctx: NodeContext, inputs: Outputs, params: dict, version: float, n_outputs: int) -> Outputs:
    outs: list[list[Item]] = [[] for _ in range(n_outputs)]
    cats = ctx.param(params, "categories.categories", None, 0, []) or []
    names = [to_str(c.get("category", "")) for c in cats]
    for i, it in enumerate(inputs[0]):
        text = to_str(ctx.param(params, "inputText", it, i, ""))
        multi = truthy(ctx.param(params, "options.multiClass", it, i, False))
        fallback = ctx.param(params, "options.fallback", it, i, "discard")
        listing = ", ".join(f"{to_str(c.get('category'))}: {to_str(ctx.resolve(c.get('description', ''), it, i))}" for c in cats)
        system = to_str(ctx.param(params, "options.systemPromptTemplate", it, i, _CLASSIFY_SYSTEM)).replace("{categories}", listing)
        rule = ("" if multi else " Only one category may be true.") + (" If none fits, all may be false." if fallback != "discard" else "")
        fmt = "Return a JSON object whose keys are exactly these category names, each with a boolean: " + json.dumps(names) + "." + rule
        reply = await chat_with_fallback(ctx, models(ctx, it, i), [
            {"role": "system", "content": system + "\n\n" + fmt}, {"role": "user", "content": text}], json_mode=True)
        try:
            verdict = _extract_json(reply["content"])
        except ValueError as e:
            raise JSError(f"Failed to parse the classifier output: {reply['content'][:200]}") from e
        hit = False
        for n, name in enumerate(names):
            if verdict.get(name) is True and n < n_outputs:
                outs[n].append(ctx.new_item(dict(it.json), it))
                hit = True
                if not multi:
                    break
        if not hit and fallback == "other" and n_outputs > len(names):
            outs[len(names)].append(ctx.new_item(dict(it.json), it))
    return outs


async def sentiment(ctx: NodeContext, inputs: Outputs, params: dict, version: float, n_outputs: int) -> Outputs:
    outs: list[list[Item]] = [[] for _ in range(n_outputs)]
    for i, it in enumerate(inputs[0]):
        text = to_str(ctx.param(params, "inputText", it, i, ""))
        cats = [c.strip() for c in to_str(ctx.param(params, "options.categories", it, i, "Positive, Neutral, Negative")).split(",") if c.strip()]
        detailed = truthy(ctx.param(params, "options.includeDetailedResults", it, i, False))
        fmt = ('Return a JSON object {"sentiment": <one of ' + json.dumps(cats) + ">"
               + (', "strength": <0..1>, "confidence": <0..1>' if detailed else "") + "}.")
        system = to_str(ctx.param(params, "options.systemPromptTemplate", it, i,
                                  "You are highly intelligent and accurate sentiment analyzer. Analyze the sentiment of the "
                                  "provided text. Categorize it into one of the following: {categories}. Use the provided "
                                  "formatting instructions. Only output the JSON.")).replace("{categories}", ", ".join(cats))
        reply = await chat_with_fallback(ctx, models(ctx, it, i), [
            {"role": "system", "content": system + "\n\n" + fmt}, {"role": "user", "content": text}], json_mode=True)
        try:
            v = _extract_json(reply["content"])
        except ValueError as e:
            raise JSError(f"Failed to parse the sentiment output: {reply['content'][:200]}") from e
        cat = v.get("sentiment")
        if cat not in cats:
            raise JSError(f"Sentiment Analysis returned an unknown category: {cat!r}")
        result: dict[str, Any] = {"category": cat}
        if detailed:
            result.update({"strength": v.get("strength"), "confidence": v.get("confidence")})
        idx = cats.index(cat)
        if idx < n_outputs:
            outs[idx].append(ctx.new_item({**it.json, "sentimentAnalysis": result}, it))
    return outs
