// Differential-test oracle: runs Code-node snippets in Node.js with the same sample items the
// Python side gets. Test tooling only: n8n2py itself never needs Node.js.
//   node run_node.js <snippet-dir> <items.json>  → JSON {name: {ok, value} | {ok:false, error}}
"use strict";
const fs = require("fs");
const path = require("path");
const vm = require("vm");

const [dir, itemsFile] = process.argv.slice(2);
const baseItems = JSON.parse(fs.readFileSync(itemsFile, "utf8"));

class Unsupported extends Error {}
const unsupported = (what) => () => {
  throw new Unsupported(what);
};

async function runOne(code) {
  const items = JSON.parse(JSON.stringify(baseItems));
  const $input = { all: () => items, first: () => items[0], last: () => items[items.length - 1], item: items[0] };
  const ctx = {
    items,
    $input,
    $json: items[0] ? items[0].json : {},
    $binary: {},
    $: unsupported("$()"),
    console: { log() {}, info() {}, warn() {}, error() {}, debug() {} },
    setTimeout: (f) => (typeof f === "function" ? f() : 0),
    clearTimeout() {},
    Buffer,
    structuredClone,
    atob,
    btoa,
  };
  for (const n of ["$node", "$now", "$today", "$env", "$vars", "$execution", "$workflow", "$prevNode", "$parameter", "DateTime", "$getWorkflowStaticData", "$items"]) {
    Object.defineProperty(ctx, n, { get: unsupported(n) });
  }
  vm.createContext(ctx);
  const script = new vm.Script(`(async () => {\n${code}\n})()`);
  const p = script.runInContext(ctx, { timeout: 5000 });
  const v = await Promise.race([p, new Promise((_, rej) => setTimeout(() => rej(new Error("TIMEOUT")), 5000))]);
  return v === undefined ? null : JSON.parse(JSON.stringify(v) ?? "null");
}

(async () => {
  const out = {};
  for (const f of fs.readdirSync(dir).filter((f) => f.endsWith(".js")).sort()) {
    const code = fs.readFileSync(path.join(dir, f), "utf8");
    try {
      out[f.replace(/\.js$/, "")] = { ok: true, value: await runOne(code) };
    } catch (e) {
      const unsup = e instanceof Unsupported || (e && e.constructor && e.constructor.name === "Unsupported");
      out[f.replace(/\.js$/, "")] = { ok: false, unsupported: unsup, error: String(e && e.message !== undefined ? e.message : e) };
    }
  }
  process.stdout.write(JSON.stringify(out));
})();
