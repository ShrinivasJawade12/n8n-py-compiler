"""AI nodes against simulated provider APIs: request shapes, tool-calling loops, memory,
output parsers, classifiers. No network: every request goes to an httpx.MockTransport that
plays the provider and records what it received."""
import asyncio
import json
import sys
from pathlib import Path

import httpx
import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from runtime.engine import Execution, NodeSpec, Workflow  # noqa: E402
from runtime.jsvalues import JSError  # noqa: E402
from runtime.nodes import ai  # noqa: E402

LC = "@n8n/n8n-nodes-langchain."


async def _trigger(ctx, inputs):
    return inputs


def node(id, type_, run=None, params=None, version=1.0, outputs=("main",), creds=()):
    async def sub(ctx, inputs):
        raise RuntimeError("sub-node")
    if run in (ai.agent, ai.chain_llm):
        fn = run

        async def run(ctx, inputs):  # noqa: F811 - bind PARAMS/version like the generated module does
            return await fn(ctx, inputs, params or {}, version)
    return NodeSpec(id, id, LC + type_, version, run or sub, list(outputs), params=params or {}, credentials=list(creds))


class Provider:
    """A scripted provider: returns `replies` in order and records request bodies."""

    def __init__(self, replies):
        self.replies, self.requests = list(replies), []

    def __call__(self, request: httpx.Request) -> httpx.Response:
        self.requests.append({"url": str(request.url), "headers": dict(request.headers), "body": json.loads(request.content or b"{}")})
        return httpx.Response(200, json=self.replies.pop(0))


def run(nodes, edges, attachments, root, items, provider, env=None, monkeypatch=None):
    for k, v in (env or {}).items():
        monkeypatch.setenv(k, v)
    trig = NodeSpec("t", "Trigger", "t", 1, _trigger, ["main"], inputs=0)
    wf = Workflow({n.id: n for n in [trig, *nodes]}, [("t", 0, root, 0), *edges], attachments=attachments)
    return asyncio.run(Execution(wf, http=httpx.MockTransport(provider)).run("t", items))


def openai_msg(content="", tool_calls=None):
    return {"choices": [{"index": 0, "message": {"role": "assistant", "content": content, "tool_calls": tool_calls}, "finish_reason": "stop"}]}


def agent_nodes(model_type, model_params, cred_type):
    return [
        node("agent", "agent", ai.agent, {"options": {"systemMessage": "Be brief."}}, 2.2),
        node("model", model_type, params=model_params, creds=[f"CRED_{cred_type.upper()}_X"]),
        node("calc", "toolCalculator"),
        node("mem", "memoryBufferWindow", params={"contextWindowLength": 2}, version=1.3),
    ]


ATT = {"agent": {"ai_languageModel": ["model"], "ai_tool": ["calc"], "ai_memory": ["mem"]}}


def test_openai_agent_runs_tool_loop_and_remembers(monkeypatch):
    p = Provider([
        openai_msg(tool_calls=[{"id": "c1", "type": "function", "function": {"name": "calc", "arguments": '{"input": "6*7"}'}}]),
        openai_msg("The answer is 42."),
        openai_msg("You asked about 6*7."),
    ])
    nodes = agent_nodes("lmChatOpenAi", {"model": {"__rl": True, "value": "gpt-4o-mini", "mode": "list"}, "options": {"temperature": 0.1}}, "openAiApi")
    env = {"CRED_OPENAIAPI_X_APIKEY": "sk-test"}
    r = run(nodes, [], ATT, "agent", [{"sessionId": "s1", "chatInput": "What is 6*7?"}], p, env, monkeypatch)
    assert r.error is None, r.error
    assert r.items("agent") == [{"json": {"output": "The answer is 42."}}]
    first, second = p.requests[0], p.requests[1]
    assert first["url"] == "https://api.openai.com/v1/chat/completions"
    assert first["headers"]["authorization"] == "Bearer sk-test"
    assert first["body"]["model"] == "gpt-4o-mini" and first["body"]["temperature"] == 0.1
    assert first["body"]["messages"][0] == {"role": "system", "content": "Be brief."}
    assert first["body"]["tools"][0]["function"]["name"] == "calc"
    assert second["body"]["messages"][-1] == {"role": "tool", "tool_call_id": "c1", "content": "42"}
    # Second execution, same session: memory supplies the previous exchange.
    r2 = run(nodes, [], ATT, "agent", [{"sessionId": "s1", "chatInput": "What did I ask?"}], p, env, monkeypatch)
    assert r2.error is None
    msgs = p.requests[2]["body"]["messages"]
    assert msgs[1] == {"role": "user", "content": "What is 6*7?"} and msgs[2] == {"role": "assistant", "content": "The answer is 42."}


def test_anthropic_agent_tool_use_protocol(monkeypatch):
    p = Provider([
        {"content": [{"type": "text", "text": "Let me compute."}, {"type": "tool_use", "id": "tu1", "name": "calc", "input": {"input": "2+3"}}]},
        {"content": [{"type": "text", "text": "5"}]},
    ])
    nodes = agent_nodes("lmChatAnthropic", {"model": {"__rl": True, "value": "claude-sonnet-4-5", "mode": "list"}}, "anthropicApi")
    r = run(nodes, [], ATT, "agent", [{"sessionId": "s2", "chatInput": "2+3?"}], p, {"CRED_ANTHROPICAPI_X_APIKEY": "k"}, monkeypatch)
    assert r.error is None, r.error
    assert r.items("agent")[0]["json"]["output"] == "5"
    req = p.requests[0]
    assert req["url"] == "https://api.anthropic.com/v1/messages"
    assert req["headers"]["x-api-key"] == "k" and req["headers"]["anthropic-version"] == "2023-06-01"
    assert req["body"]["system"] == "Be brief." and req["body"]["max_tokens"] == 4096
    assert req["body"]["tools"][0]["input_schema"]["properties"] == {"input": {"type": "string"}}
    follow = p.requests[1]["body"]["messages"]
    assert follow[1]["content"][1] == {"type": "tool_use", "id": "tu1", "name": "calc", "input": {"input": "2+3"}}
    assert follow[2] == {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "tu1", "content": "5"}]}


def test_gemini_agent_function_calling(monkeypatch):
    p = Provider([
        {"candidates": [{"content": {"role": "model", "parts": [{"functionCall": {"name": "calc", "args": {"input": "10/4"}}}]}}]},
        {"candidates": [{"content": {"role": "model", "parts": [{"text": "2.5"}]}}]},
    ])
    nodes = agent_nodes("lmChatGoogleGemini", {"modelName": "models/gemini-2.0-flash"}, "googlePalmApi")
    r = run(nodes, [], ATT, "agent", [{"sessionId": "s3", "chatInput": "10/4"}], p, {"CRED_GOOGLEPALMAPI_X_APIKEY": "g"}, monkeypatch)
    assert r.error is None, r.error
    assert r.items("agent")[0]["json"]["output"] == "2.5"
    req = p.requests[0]
    assert req["url"] == "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.0-flash:generateContent"
    assert req["headers"]["x-goog-api-key"] == "g"
    assert req["body"]["systemInstruction"] == {"parts": [{"text": "Be brief."}]}
    assert p.requests[1]["body"]["contents"][-1]["parts"][0]["functionResponse"] == {"name": "calc", "response": {"content": "2.5"}}


def test_openai_compatible_providers_use_their_base_urls(monkeypatch):
    for type_, cred, url in [("lmChatOpenRouter", "openRouterApi", "https://openrouter.ai/api/v1/chat/completions"),
                             ("lmChatGroq", "groqApi", "https://api.groq.com/openai/v1/chat/completions"),
                             ("lmChatDeepSeek", "deepSeekApi", "https://api.deepseek.com/chat/completions")]:
        p = Provider([openai_msg("hi")])
        nodes = [node("agent", "agent", ai.agent, {}, 2.2), node("model", type_, params={"model": "m"}, creds=[f"CRED_{cred.upper()}_X"])]
        r = run(nodes, [], {"agent": {"ai_languageModel": ["model"]}}, "agent", [{"chatInput": "hello"}], p,
                {f"CRED_{cred.upper()}_X_APIKEY": "k"}, monkeypatch)
        assert r.error is None, (type_, r.error)
        assert p.requests[0]["url"] == url, type_


def test_agent_without_prompt_fails_like_n8n(monkeypatch):
    nodes = [node("agent", "agent", ai.agent, {}, 2.2), node("model", "lmChatOpenAi", params={"model": "m"}, creds=["CRED_OPENAIAPI_X"])]
    r = run(nodes, [], {"agent": {"ai_languageModel": ["model"]}}, "agent", [{}], Provider([]),
            {"CRED_OPENAIAPI_X_APIKEY": "k"}, monkeypatch)
    assert r.error is not None and "No prompt specified" in str(r.error)


def test_chain_with_structured_parser(monkeypatch):
    p = Provider([openai_msg('```json\n{"city": "Paris", "population": 2100000}\n```')])
    nodes = [node("chain", "chainLlm", ai.chain_llm, {"promptType": "define", "text": "Largest city in France?", "hasOutputParser": True}, 1.5),
             node("model", "lmChatOpenAi", params={"model": "m"}, creds=["CRED_OPENAIAPI_X"]),
             node("parser", "outputParserStructured", params={"jsonSchemaExample": '{"city": "x", "population": 1}'}, version=1.2)]
    att = {"chain": {"ai_languageModel": ["model"], "ai_outputParser": ["parser"]}}
    r = run(nodes, [], att, "chain", [{}], p, {"CRED_OPENAIAPI_X_APIKEY": "k"}, monkeypatch)
    assert r.error is None, r.error
    assert r.items("chain") == [{"json": {"output": {"city": "Paris", "population": 2100000}}}]
    assert "JSON Schema" in p.requests[0]["body"]["messages"][-1]["content"]
    # Output that does not match the schema is an error, as in n8n.
    p2 = Provider([openai_msg('{"city": "Paris"}')])
    r2 = run(nodes, [], att, "chain", [{}], p2, None, monkeypatch)
    assert r2.error is not None and "population" in str(r2.error)


def test_chain_without_parser_returns_text(monkeypatch):
    p = Provider([openai_msg("Bonjour")])
    nodes = [node("chain", "chainLlm", ai.chain_llm, {"promptType": "define", "text": "Say hello in French",
                                                      "messages": {"messageValues": [{"message": "Answer in one word."}]}}, 1.5),
             node("model", "lmChatOpenAi", params={"model": "m"}, creds=["CRED_OPENAIAPI_X"])]
    r = run(nodes, [], {"chain": {"ai_languageModel": ["model"]}}, "chain", [{}], p, {"CRED_OPENAIAPI_X_APIKEY": "k"}, monkeypatch)
    assert r.items("chain") == [{"json": {"text": "Bonjour"}}]
    assert p.requests[0]["body"]["messages"][0] == {"role": "system", "content": "Answer in one word."}


def test_text_classifier_routes_and_falls_back(monkeypatch):
    params = {"inputText": "", "categories": {"categories": [{"category": "billing"}, {"category": "bug"}]}, "options": {"fallback": "other"}}
    cls = node("cls", "textClassifier", None, params, 1.1, outputs=("billing", "bug", "other"))

    async def run_cls(ctx, inputs):
        return await ai.text_classifier(ctx, inputs, params, 1.1, 3)
    cls.run = run_cls
    nodes = [cls, node("model", "lmChatOpenAi", params={"model": "m"}, creds=["CRED_OPENAIAPI_X"])]
    p = Provider([openai_msg('{"billing": false, "bug": true}'), openai_msg('{"billing": false, "bug": false}')])
    r = run(nodes, [], {"cls": {"ai_languageModel": ["model"]}}, "cls", [{"t": 1}, {"t": 2}], p, {"CRED_OPENAIAPI_X_APIKEY": "k"}, monkeypatch)
    assert r.error is None, r.error
    assert [len(o) for o in r.outputs["cls"][-1]] == [0, 1, 1]
    assert p.requests[0]["body"]["response_format"] == {"type": "json_object"}


def test_information_extractor_from_attributes(monkeypatch):
    params = {"text": "Ann is 31.", "attributes": {"attributes": [{"name": "name", "type": "string", "required": True},
                                                                   {"name": "age", "type": "number"}]}}
    p = Provider([openai_msg('{"name": "Ann", "age": 31}')])
    nodes = [node("ex", "informationExtractor", lambda c, i: ai.information_extractor(c, i, params, 1.0), params),
             node("model", "lmChatOpenAi", params={"model": "m"}, creds=["CRED_OPENAIAPI_X"])]
    r = run(nodes, [], {"ex": {"ai_languageModel": ["model"]}}, "ex", [{}], p, {"CRED_OPENAIAPI_X_APIKEY": "k"}, monkeypatch)
    assert r.items("ex") == [{"json": {"output": {"name": "Ann", "age": 31}}}]


def test_openai_node_message_a_model(monkeypatch):
    params = {"modelId": {"__rl": True, "value": "gpt-4o", "mode": "list"}, "messages": {"values": [{"content": "Hi"}]}}
    n = NodeSpec("oa", "OpenAI", LC + "openAi", 1.8, lambda c, i: ai.openai(c, i, params, 1.8), ["main"], credentials=["CRED_OPENAIAPI_X"])
    p = Provider([openai_msg("Hello!")])
    r = run([n], [], {}, "oa", [{}], p, {"CRED_OPENAIAPI_X_APIKEY": "k"}, monkeypatch)
    assert r.error is None, r.error
    assert r.items("oa")[0]["json"]["message"]["content"] == "Hello!"
    assert p.requests[0]["body"] == {"model": "gpt-4o", "messages": [{"role": "user", "content": "Hi"}]}


def test_calculator_is_arithmetic_only():
    assert ai.calculate("2 * (3 + 4) ^ 2") == 98
    for bad in ["__import__('os')", "a + 1", "2 ** 100000", "().__class__"]:
        with pytest.raises((ValueError, SyntaxError)):
            ai.calculate(bad)


def test_memory_requires_session_id(monkeypatch):
    nodes = agent_nodes("lmChatOpenAi", {"model": "m"}, "openAiApi")
    r = run(nodes, [], ATT, "agent", [{"chatInput": "hi"}], Provider([]), {"CRED_OPENAIAPI_X_APIKEY": "k"}, monkeypatch)
    assert isinstance(r.error.error, JSError) and "session" in str(r.error).lower()


# --- newer node versions (n8n 2.50.11) ---------------------------------------------------

def responses_msg(text="", calls=()):
    out = [{"type": "function_call", "call_id": c[0], "name": c[1], "arguments": c[2]} for c in calls]
    if text:
        out.append({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": text}]})
    return {"output": out}


def test_openai_chat_model_13_uses_responses_api(monkeypatch):
    p = Provider([responses_msg(calls=[("c1", "calc", '{"input": "1+1"}')]), responses_msg("2")])
    nodes = [node("agent", "agent", ai.agent, {"options": {"systemMessage": "S"}}, 3.1),
             node("model", "lmChatOpenAi", params={}, version=1.3, creds=["CRED_OPENAIAPI_X"]), node("calc", "toolCalculator")]
    r = run(nodes, [], {"agent": {"ai_languageModel": ["model"], "ai_tool": ["calc"]}}, "agent", [{"chatInput": "1+1?"}], p,
            {"CRED_OPENAIAPI_X_APIKEY": "k"}, monkeypatch)
    assert r.error is None, r.error
    assert r.items("agent") == [{"json": {"output": "2"}}]
    first, second = p.requests[0], p.requests[1]
    assert first["url"] == "https://api.openai.com/v1/responses"
    assert first["body"]["model"] == "gpt-5-mini" and first["body"]["instructions"] == "S"
    assert first["body"]["tools"][0] == {"type": "function", "name": "calc", "description": first["body"]["tools"][0]["description"],
                                         "parameters": {"type": "object", "properties": {"input": {"type": "string"}}, "required": ["input"]}}
    assert {"type": "function_call_output", "call_id": "c1", "output": "2"} in second["body"]["input"]


def test_agent_v3_max_iterations_is_an_error_v2_is_output(monkeypatch):
    loop = {"choices": [{"message": {"role": "assistant", "content": "", "tool_calls": [
        {"id": "c", "type": "function", "function": {"name": "calc", "arguments": '{"input": "1"}'}}]}}]}
    att = {"agent": {"ai_languageModel": ["model"], "ai_tool": ["calc"]}}
    for version, expect_error in ((3.0, True), (2.2, False)):
        nodes = [node("agent", "agent", ai.agent, {"options": {"maxIterations": 2}}, version),
                 node("model", "lmChatOpenAi", params={"model": "m"}, creds=["CRED_OPENAIAPI_X"]), node("calc", "toolCalculator")]
        r = run(nodes, [], att, "agent", [{"chatInput": "x"}], Provider([loop, loop]), {"CRED_OPENAIAPI_X_APIKEY": "k"}, monkeypatch)
        if expect_error:
            assert r.error is not None and "Max iterations (2) reached" in str(r.error)
        else:
            assert r.items("agent") == [{"json": {"output": "Agent stopped due to max iterations."}}]


def test_agent_v3_force_tool_call_first_iteration(monkeypatch):
    p = Provider([{"content": [{"type": "tool_use", "id": "t", "name": "calc", "input": {"input": "2"}}]},
                  {"content": [{"type": "text", "text": "2"}]}])
    nodes = [node("agent", "agent", ai.agent, {"options": {"forceToolCallOnFirstIteration": True}}, 3.1),
             node("model", "lmChatAnthropic", params={}, version=1.6, creds=["CRED_ANTHROPICAPI_X"]), node("calc", "toolCalculator")]
    r = run(nodes, [], {"agent": {"ai_languageModel": ["model"], "ai_tool": ["calc"]}}, "agent", [{"chatInput": "x"}], p,
            {"CRED_ANTHROPICAPI_X_APIKEY": "k"}, monkeypatch)
    assert r.error is None, r.error
    assert p.requests[0]["body"]["tool_choice"] == {"type": "any"} and "tool_choice" not in p.requests[1]["body"]
    assert p.requests[0]["body"]["model"] == "claude-sonnet-5"  # lmChatAnthropic 1.6 default


def test_anthropic_adaptive_thinking(monkeypatch):
    p = Provider([{"content": [{"type": "text", "text": "ok"}]}])
    nodes = [node("chain", "chainLlm", ai.chain_llm, {"promptType": "define", "text": "hi"}, 1.9),
             node("model", "lmChatAnthropic", params={"options": {"thinkingMode": "adaptive", "temperature": 0.5}}, version=1.5,
                  creds=["CRED_ANTHROPICAPI_X"])]
    r = run(nodes, [], {"chain": {"ai_languageModel": ["model"]}}, "chain", [{}], p, {"CRED_ANTHROPICAPI_X_APIKEY": "k"}, monkeypatch)
    assert r.error is None, r.error
    b = p.requests[0]["body"]
    assert b["thinking"] == {"type": "adaptive"} and b["output_config"] == {"effort": "medium"} and "temperature" not in b
    assert b["model"] == "claude-sonnet-4-6"


def test_memory_14_is_scoped_per_memory_node(monkeypatch):
    replies = [openai_msg("a"), openai_msg("b")]
    p = Provider(replies)
    for name, version in (("Mem A", 1.4), ("Mem B", 1.4)):
        nodes = [node("agent", "agent", ai.agent, {}, 2.2), node("model", "lmChatOpenAi", params={"model": "m"}, creds=["CRED_OPENAIAPI_X"]),
                 NodeSpec("mem", name, LC + "memoryBufferWindow", version, None, ["main"], params={})]
        run(nodes, [], {"agent": {"ai_languageModel": ["model"], "ai_memory": ["mem"]}}, "agent",
            [{"sessionId": "scoped", "chatInput": name}], p, {"CRED_OPENAIAPI_X_APIKEY": "k"}, monkeypatch)
    # The second memory node (different name) does not see the first one's history.
    assert [m["role"] for m in p.requests[1]["body"]["messages"]] == ["system", "user"]


def test_openai_node_v2_response(monkeypatch):
    params = {"modelId": {"__rl": True, "value": "gpt-4.1", "mode": "list"}, "responses": {"values": [{"content": "Hi"}]},
              "options": {"instructions": "Be nice", "textFormat": {"textOptions": {"type": "json_object"}}}}
    n = NodeSpec("oa", "OpenAI", LC + "openAi", 2.1, lambda c, i: ai.openai(c, i, params, 2.1), ["main"], credentials=["CRED_OPENAIAPI_X"])
    p = Provider([{"id": "r1", "output": [{"type": "reasoning"}, {"type": "message", "content": [{"type": "output_text", "text": '{"a": 1}'}]}]}])
    r = run([n], [], {}, "oa", [{}], p, {"CRED_OPENAIAPI_X_APIKEY": "k"}, monkeypatch)
    assert r.error is None, r.error
    assert r.items("oa") == [{"json": {"output": [{"type": "message", "content": [{"type": "output_text", "text": {"a": 1}}]}]}}]
    b = p.requests[0]["body"]
    assert p.requests[0]["url"].endswith("/v1/responses") and b["store"] is True and b["parallel_tool_calls"] is True
    assert b["input"][0]["role"] == "system" and b["input"][1] == {"role": "user", "content": [{"type": "input_text", "text": "Hi"}]}


def test_chat_model_default_models_by_version(monkeypatch):
    """An export omits parameters left at their default; n8n 2.50.11 defaults per version."""
    gem = {"candidates": [{"content": {"role": "model", "parts": [{"text": "ok"}]}}]}
    cases = [("lmChatGoogleGemini", "googlePalmApi", 1.0, gem, "/models/gemini-2.5-flash:generateContent"),
             ("lmChatGoogleGemini", "googlePalmApi", 1.2, gem, "/models/gemini-3-flash-preview:generateContent"),
             ("lmChatDeepSeek", "deepSeekApi", 1.0, openai_msg("ok"), "deepseek-chat"),
             ("lmChatDeepSeek", "deepSeekApi", 1.1, openai_msg("ok"), "deepseek-flash"),
             ("lmChatOpenAi", "openAiApi", 1.1, openai_msg("ok"), "gpt-4o-mini")]
    for kind, cred, version, reply, expect in cases:
        p = Provider([reply])
        nodes = agent_nodes(kind, {}, cred)
        for n in nodes:
            if n.name == "model":
                n.version = version
        r = run(nodes, [], {"agent": {"ai_languageModel": ["model"]}}, "agent", [{"chatInput": "x"}], p,
                {f"CRED_{cred.upper()}_X_APIKEY": "k"}, monkeypatch)
        assert r.error is None, (kind, version, r.error)
        req = p.requests[0]
        assert req["url"].endswith(expect) if kind == "lmChatGoogleGemini" else req["body"]["model"] == expect, (kind, version, req)


def test_gemini_12_resource_locator_model(monkeypatch):
    p = Provider([{"candidates": [{"content": {"role": "model", "parts": [{"text": "ok"}]}}]}])
    nodes = agent_nodes("lmChatGoogleGemini", {"modelName": {"__rl": True, "mode": "id", "value": "models/gemini-3-pro"}}, "googlePalmApi")
    for n in nodes:
        if n.name == "model":
            n.version = 1.2
    r = run(nodes, [], {"agent": {"ai_languageModel": ["model"]}}, "agent", [{"chatInput": "x"}], p, {"CRED_GOOGLEPALMAPI_X_APIKEY": "g"}, monkeypatch)
    assert r.error is None, r.error
    assert p.requests[0]["url"].endswith("/models/gemini-3-pro:generateContent")


def p_none(r):
    return "agent" not in r.outputs  # refused before any request or output


def test_azure_11_unsupported_options_are_refused(monkeypatch):
    for params in ({"model": "d", "modelFamily": "anthropic"}, {"model": "d", "responsesApiEnabled": True},
                   {"model": "d", "authentication": "azureEntraCognitiveServicesOAuth2Api"}):
        nodes = agent_nodes("lmChatAzureOpenAi", params, "azureOpenAiApi")
        r = run(nodes, [], {"agent": {"ai_languageModel": ["model"]}}, "agent", [{"chatInput": "x"}], Provider([]),
                {"CRED_AZUREOPENAIAPI_X_APIKEY": "a"}, monkeypatch)
        assert r.error is not None and "azure" in str(r.error).lower(), (params, r.error)
        assert p_none(r), params
