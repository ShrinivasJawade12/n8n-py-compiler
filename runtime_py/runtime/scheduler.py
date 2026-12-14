"""Runs Schedule Trigger nodes: fixed intervals and 5/6-field cron expressions (no external deps)."""
from __future__ import annotations

import asyncio
import datetime as _dt
import logging
from typing import Awaitable, Callable

log = logging.getLogger("n8n2py.scheduler")

_RANGES = [(0, 59), (0, 59), (0, 23), (1, 31), (1, 12), (0, 6)]  # sec min hour dom mon dow


def _field(spec: str, lo: int, hi: int) -> set[int]:
    out: set[int] = set()
    for part in spec.split(","):
        step = 1
        if "/" in part:
            part, s = part.split("/", 1)
            step = int(s)
        if part in ("*", "?"):
            a, b = lo, hi
        elif "-" in part:
            a, b = (int(x) for x in part.split("-", 1))
        else:
            a = b = int(part)
            if step != 1:
                b = hi
        if a < lo or b > hi or step < 1:
            raise ValueError(f"cron field '{spec}' out of range {lo}-{hi}")
        out.update(range(a, b + 1, step))
    return out


class Cron:
    def __init__(self, expr: str) -> None:
        parts = expr.split()
        if len(parts) == 5:
            parts = ["0"] + parts
        if len(parts) != 6:
            raise ValueError(f"cron expression '{expr}' must have 5 or 6 fields")
        parts[5] = parts[5].replace("7", "0")
        self.sets = [_field(p, lo, hi) for p, (lo, hi) in zip(parts, _RANGES)]
        self.dom_any, self.dow_any = parts[3] in ("*", "?"), parts[5] in ("*", "?")

    def matches(self, t: _dt.datetime) -> bool:
        s, mi, h, dom, mon, dow = self.sets
        day_ok = (t.day in dom) if self.dow_any else (t.isoweekday() % 7 in dow) if self.dom_any else (t.day in dom or t.isoweekday() % 7 in dow)
        return t.second in s and t.minute in mi and t.hour in h and t.month in mon and day_ok

    def next_after(self, t: _dt.datetime) -> _dt.datetime:
        """Next firing time; searches minute by minute, then picks the second."""
        c = t.replace(microsecond=0) + _dt.timedelta(seconds=1)
        for _ in range(366 * 24 * 60 * 5):
            s, mi, h, _dom, mon, _dow = self.sets
            if c.month in mon and c.hour in h and c.minute in mi and self.matches(c.replace(second=min(s))):
                later = [x for x in sorted(s) if x >= c.second]
                if later:
                    return c.replace(second=later[0])
            c = (c + _dt.timedelta(minutes=1)).replace(second=0)
        raise ValueError("cron expression never fires")


async def run_forever(entries: list[dict], fire: Callable[[], Awaitable[None]], now: Callable[[], _dt.datetime]) -> None:
    async def one(e: dict) -> None:
        if "every_s" in e:
            while True:
                await asyncio.sleep(max(1, e["every_s"]))
                await fire()
        else:
            cron = Cron(e["cron"])
            while True:
                t = now()
                nxt = cron.next_after(t)
                await asyncio.sleep((nxt - t).total_seconds())
                await fire()

    await asyncio.gather(*(one(e) for e in entries))
