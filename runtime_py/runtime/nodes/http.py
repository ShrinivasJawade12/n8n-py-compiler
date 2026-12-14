"""HTTP Request node (v3/v4)."""
from __future__ import annotations

import base64
import json
from typing import Any

import httpx

from ..engine import NodeContext
from ..items import Item
from ..jsvalues import U, JSError, Unsupported, to_json_value, to_num, to_str, truthy

Outputs = list[list[Item]]


class HttpError(JSError):
    def __init__(self, status: int, body: str) -> None:
        super().__init__(f"Request failed with status code {status}")
        self.status, self.body = status, body


def _pairs(ctx: NodeContext, params: dict, key: str, it: Item, i: int) -> list[tuple[str, str]]:
    rows = (params.get(key) or {}).get("parameters") or []
    out = []
    for r in rows:
        name = to_str(ctx.resolve(r.get("name", ""), it, i))
        val = ctx.resolve(r.get("value", ""), it, i)
        out.append((name, val if isinstance(val, str) else to_str(val)))
    return out


def _auth(ctx: NodeContext, params: dict, it: Item, i: int, headers: dict, query: list, predefined: str | None) -> Any:
    mode = ctx.param(params, "authentication", it, i, "none")
    if mode == "none":
        return None
    if mode == "predefinedCredentialType":
        if not predefined:
            raise Unsupported("HTTP Request predefined credential type")
        kind = predefined  # resolved at compile time (nodeCredentialType or the attached credential)
    elif mode == "genericCredentialType":
        kind = ctx.param(params, "genericAuthType", it, i, "")
    else:
        raise Unsupported(f"HTTP Request authentication '{mode}'")
    if not ctx.spec.credentials:
        raise JSError(f"HTTP Request uses {kind} but no credential is attached")
    cred = ctx.credential(ctx.spec.credentials[0])
    if kind == "httpHeaderAuth":
        headers[cred["name"]] = cred["value"]
    elif kind == "httpBasicAuth":
        return httpx.BasicAuth(cred.get("user", ""), cred.get("password", ""))
    elif kind == "httpQueryAuth":
        query.append((cred["name"], cred["value"]))
    elif kind == "httpBearerAuth":
        headers["Authorization"] = f"Bearer {cred['token']}"
    else:
        raise Unsupported(f"HTTP Request generic auth '{kind}'")
    return None


async def request(ctx: NodeContext, inputs: Outputs, params: dict, version: float, predefined: str | None = None) -> Outputs:
    out: list[Item] = []
    opts = params.get("options") or {}
    transport = ctx.ex.http
    if isinstance(transport, dict):  # per-node transports (tests inject mocks this way)
        transport = transport.get(ctx.spec.id) or transport.get("*")
    async with httpx.AsyncClient(transport=transport, follow_redirects=True) as client:
        for i, it in enumerate(inputs[0]):
            method = to_str(ctx.param(params, "method", it, i, "GET")).upper()
            url = to_str(ctx.param(params, "url", it, i, ""))
            if not url:
                raise JSError("The URL parameter is empty")
            headers: dict[str, str] = {}
            query: list[tuple[str, str]] = []
            if truthy(ctx.param(params, "sendQuery", it, i, False)):
                if ctx.param(params, "specifyQuery", it, i, "keypair") != "keypair":
                    raise Unsupported("HTTP Request query as JSON")
                query += _pairs(ctx, params, "queryParameters", it, i)
            if truthy(ctx.param(params, "sendHeaders", it, i, False)):
                if ctx.param(params, "specifyHeaders", it, i, "keypair") != "keypair":
                    raise Unsupported("HTTP Request headers as JSON")
                headers.update(_pairs(ctx, params, "headerParameters", it, i))
            auth = _auth(ctx, params, it, i, headers, query, predefined)
            kwargs: dict[str, Any] = {}
            if truthy(ctx.param(params, "sendBody", it, i, False)):
                ct = ctx.param(params, "contentType", it, i, "json")
                spec = ctx.param(params, "specifyBody", it, i, "keypair")
                if ct == "json":
                    if spec == "json":
                        body = ctx.param(params, "jsonBody", it, i, "")
                        kwargs["json"] = to_json_value(json.loads(body) if isinstance(body, str) else body)
                    else:
                        kwargs["json"] = {k: v for k, v in _body_pairs(ctx, params, it, i)}
                elif ct == "form-urlencoded":
                    kwargs["data"] = dict(_body_pairs(ctx, params, it, i))
                elif ct == "raw":
                    headers.setdefault("Content-Type", to_str(ctx.param(params, "rawContentType", it, i, "text/plain")))
                    kwargs["content"] = to_str(ctx.param(params, "body", it, i, ""))
                else:
                    raise Unsupported(f"HTTP Request body content type '{ct}'")
            timeout = ctx.resolve(opts.get("timeout", U), it, i)
            resp = await client.request(method, url, params=query or None, headers=headers, auth=auth,
                                        timeout=(to_num(timeout) / 1000) if timeout is not U else 300.0, **kwargs)
            never_error = truthy(ctx.resolve(((opts.get("response") or {}).get("response") or {}).get("neverError", False), it, i))
            if resp.status_code >= 400 and not never_error:
                raise HttpError(resp.status_code, resp.text[:2000])
            rconf = (opts.get("response") or {}).get("response") or {}
            fmt = ctx.resolve(rconf.get("responseFormat", "autodetect"), it, i)
            full = truthy(ctx.resolve(rconf.get("fullResponse", False), it, i))
            data = _decode(resp, fmt, to_str(ctx.resolve(rconf.get("outputPropertyName", "data"), it, i)))
            if full:
                out.append(ctx.new_item({"body": data, "headers": dict(resp.headers), "statusCode": resp.status_code,
                                         "statusMessage": resp.reason_phrase}, it))
            elif isinstance(data, list):
                out.extend(ctx.new_item(d if isinstance(d, dict) else {"data": d}, it) for d in data)
            elif isinstance(data, dict):
                out.append(ctx.new_item(data, it))
            else:
                out.append(ctx.new_item({"data": data}, it))
    return [out]


def _body_pairs(ctx: NodeContext, params: dict, it: Item, i: int) -> list[tuple[str, Any]]:
    rows = (params.get("bodyParameters") or {}).get("parameters") or []
    return [(to_str(ctx.resolve(r.get("name", ""), it, i)), to_json_value(ctx.resolve(r.get("value", ""), it, i))) for r in rows]


def _decode(resp: httpx.Response, fmt: str, prop: str) -> Any:
    ctype = resp.headers.get("content-type", "")
    if fmt == "json" or (fmt == "autodetect" and "json" in ctype):
        if not resp.content:
            return {}
        try:
            return resp.json()
        except ValueError as e:
            if fmt == "json":
                raise JSError("Response body is not valid JSON") from e
            return resp.text
    if fmt in ("text", "autodetect"):
        return resp.text
    if fmt == "file":
        return {"data": base64.b64encode(resp.content).decode(), "mimeType": ctype}
    raise Unsupported(f"HTTP Request response format '{fmt}'")
