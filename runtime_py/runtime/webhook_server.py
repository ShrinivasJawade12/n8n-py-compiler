"""FastAPI app exposing the workflow's Webhook triggers (generated only when one exists)."""
from __future__ import annotations

from typing import Any, Callable

from fastapi import FastAPI, Request
from fastapi.responses import JSONResponse

from .engine import Execution, Workflow
from .nodes.triggers import webhook_items

_background: set = set()  # keep references to fire-and-forget executions


def build_app(workflow: Workflow, hooks: list[dict[str, Any]], make_execution: Callable[[], Execution] | None = None) -> FastAPI:
    app = FastAPI(title=workflow.meta.get("name") or "n8n2py workflow")

    def make_handler(h: dict[str, Any]) -> Callable[[Request], Any]:
        # A closure, not a default argument: FastAPI would treat extra parameters as request inputs.
        async def handler(request: Request) -> Any:
            try:
                body: Any = await request.json()
            except ValueError:
                body = (await request.body()).decode("utf-8", "replace")
            items = webhook_items(request.method, dict(request.headers), dict(request.query_params), body, dict(request.path_params))
            ex = make_execution() if make_execution else Execution(workflow, mode="webhook")
            if h["response_mode"] == "onReceived":
                import asyncio

                task = asyncio.get_running_loop().create_task(ex.run(h["node"], items))
                _background.add(task)
                task.add_done_callback(_background.discard)
                return JSONResponse({"message": "Workflow was started"}, status_code=h.get("response_code", 200))
            result = await ex.run(h["node"], items)
            if result.error:
                return JSONResponse({"message": "Error in workflow"}, status_code=500)
            data = result.last_items()
            return JSONResponse(data[0]["json"] if data else {}, status_code=h.get("response_code", 200))

        return handler

    def make_chat_handler(h: dict[str, Any]) -> Callable[[Request], Any]:
        # Chat Trigger: POST {"chatInput": ..., "sessionId": ...}; replies with the last node's output.
        async def handler(request: Request) -> Any:
            try:
                body: Any = await request.json()
            except ValueError:
                return JSONResponse({"message": "expected a JSON body with chatInput and sessionId"}, status_code=400)
            item = {"sessionId": body.get("sessionId") or "default", "action": body.get("action") or "sendMessage",
                    "chatInput": body.get("chatInput", "")}
            ex = make_execution() if make_execution else Execution(workflow, mode="webhook")
            result = await ex.run(h["node"], [item])
            if result.error:
                return JSONResponse({"message": "Error in workflow"}, status_code=500)
            data = result.last_items()
            return JSONResponse(data[0]["json"] if data else {})

        return handler

    for h in hooks:
        if h.get("kind") == "chat":
            app.add_api_route(f"/webhook/{h['node']}/chat", make_chat_handler(h), methods=["POST"])
        else:
            app.add_api_route("/webhook/" + h["path"].lstrip("/"), make_handler(h), methods=[h["method"]])
    return app
