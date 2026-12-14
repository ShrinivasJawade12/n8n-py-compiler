"""Trigger nodes. A trigger's output is the items it starts an execution with."""
from __future__ import annotations

import datetime as _dt
from typing import Any

from ..jsvalues import Unsupported, to_num, to_str


def manual_items() -> list[dict[str, Any]]:
    return [{}]


def webhook_items(method: str, headers: dict, query: dict, body: Any, params: dict | None = None) -> list[dict[str, Any]]:
    return [{"headers": headers, "params": params or {}, "query": query, "body": body, "webhookUrl": "", "executionMode": "production"}]


def schedule_items(now: _dt.datetime, tz: str | None = None) -> list[dict[str, Any]]:
    return [{
        "timestamp": now.isoformat(timespec="milliseconds"),
        "Readable date": f"{now.strftime('%B')} {now.day}, {now.year}, {(now.hour % 12) or 12}:{now.strftime('%M:%S %p')}",
        "Readable time": now.strftime("%I:%M:%S %p"),
        "Day of week": now.strftime("%A"),
        "Year": now.strftime("%Y"),
        "Month": now.strftime("%B"),
        "Day of month": now.strftime("%d"),
        "Hour": now.strftime("%H"),
        "Minute": now.strftime("%M"),
        "Second": now.strftime("%S"),
        "Timezone": tz or "UTC",
    }]


def schedule_intervals(rule: dict) -> list[dict[str, Any]]:
    """Normalise Schedule Trigger rules into `{"every_s": n}` or `{"cron": expr}` entries."""
    out = []
    for r in (rule or {}).get("interval") or [{}]:
        field = r.get("field", "days")
        if field == "seconds":
            out.append({"every_s": int(to_num(r.get("secondsInterval", 30)))})
        elif field == "minutes":
            out.append({"every_s": 60 * int(to_num(r.get("minutesInterval", 5)))})
        elif field == "hours":
            out.append({"cron": f"{int(to_num(r.get('triggerAtMinute', 0)))} */{int(to_num(r.get('hoursInterval', 1)))} * * *"})
        elif field == "days":
            out.append({"cron": f"{int(to_num(r.get('triggerAtMinute', 0)))} {int(to_num(r.get('triggerAtHour', 0)))} */{int(to_num(r.get('daysInterval', 1)))} * *"})
        elif field == "cronExpression":
            out.append({"cron": to_str(r.get("expression", ""))})
        else:
            raise Unsupported(f"Schedule Trigger interval '{field}'")
    return out
