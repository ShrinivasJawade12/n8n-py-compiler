async function f(x) { return x * 2 }
const vals = await Promise.all(items.map(async i => await f(i.json.id)))
await new Promise(r => setTimeout(r, 1000))
return [{json: {vals}}]
