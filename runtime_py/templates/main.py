"""Command-line entry point for the migrated n8n workflow.

    python main.py run [--trigger NODE_ID] [--input items.json]   run once, print the output
    python main.py serve [--host 127.0.0.1] [--port 8000]          webhooks, chat triggers, schedules
                       chat trigger: POST /webhook/<node id>/chat  {"chatInput": "...", "sessionId": "..."}
"""
from __future__ import annotations

import argparse
import asyncio
import datetime as _dt
import json
import logging
import sys
from pathlib import Path

from runtime.config import load_dotenv
from runtime.engine import Execution
from workflow.graph import TRIGGERS, WORKFLOW

log = logging.getLogger("n8n2py")


def default_items(trigger: dict) -> list:
    if trigger["kind"] == "webhook":
        return [{"headers": {}, "params": {}, "query": {}, "body": {}}]
    if trigger["kind"] == "chat":
        return [{"sessionId": "cli", "action": "sendMessage", "chatInput": input("chat> ")}]
    if trigger["kind"] == "schedule":
        from runtime.nodes.triggers import schedule_items

        return schedule_items(_dt.datetime.now(_dt.timezone.utc))
    return [{}]


def cmd_run(args: argparse.Namespace) -> int:
    trigger = args.trigger or next(iter(TRIGGERS))
    if trigger not in TRIGGERS:
        print(f"unknown trigger '{trigger}'; choose from {sorted(TRIGGERS)}", file=sys.stderr)
        return 2
    items = json.loads(Path(args.input).read_text(encoding="utf-8")) if args.input else default_items(TRIGGERS[trigger])
    result = asyncio.run(Execution(WORKFLOW, mode="manual").run(trigger, items))
    out = {"executed": result.executed, "last_node": result.last_node, "output": result.last_items()}
    if result.error:
        out["error"] = str(result.error)
    print(json.dumps(out, indent=2, ensure_ascii=False, default=str))
    return 1 if result.error else 0


def cmd_serve(args: argparse.Namespace) -> int:
    hooks = [dict(node=k, **v) for k, v in TRIGGERS.items() if v["kind"] in ("webhook", "chat") and not v.get("disabled")]
    schedules = [(k, v) for k, v in TRIGGERS.items() if v["kind"] == "schedule" and not v.get("disabled")]
    if not hooks and not schedules:
        print("this workflow has no webhook or schedule trigger; use 'run'", file=sys.stderr)
        return 2

    async def main() -> None:
        tasks = []
        if schedules:
            from runtime.context import utc_now
            from runtime.nodes.triggers import schedule_intervals, schedule_items
            from runtime.scheduler import run_forever

            for node, t in schedules:
                async def fire(node: str = node) -> None:
                    result = await Execution(WORKFLOW, mode="trigger").run(node, schedule_items(utc_now()))
                    if result.error:
                        log.error("scheduled run of %s failed: %s", node, result.error)

                tasks.append(asyncio.create_task(run_forever(schedule_intervals(t["rule"]), fire, utc_now)))
        if hooks:
            import uvicorn

            from runtime.webhook_server import build_app

            await uvicorn.Server(uvicorn.Config(build_app(WORKFLOW, hooks), host=args.host, port=args.port)).serve()
        else:
            await asyncio.gather(*tasks)

    asyncio.run(main())
    return 0


def main(argv: list[str] | None = None) -> int:
    load_dotenv()
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s %(name)s: %(message)s")
    p = argparse.ArgumentParser(description=WORKFLOW.meta.get("name") or "migrated n8n workflow")
    sub = p.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run", help="run the workflow once")
    r.add_argument("--trigger", help="trigger node id")
    r.add_argument("--input", help="JSON file with the trigger's output items")
    s = sub.add_parser("serve", help="serve webhooks and run schedules")
    s.add_argument("--host", default="127.0.0.1")
    s.add_argument("--port", type=int, default=8000)
    args = p.parse_args(argv)
    return cmd_run(args) if args.cmd == "run" else cmd_serve(args)


if __name__ == "__main__":
    sys.exit(main())
