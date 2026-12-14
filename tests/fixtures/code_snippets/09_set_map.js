const s = new Set(items.flatMap(i => i.json.tags || []))
s.add("a"); s.add("z")
const m = new Map()
for (const it of items) m.set(it.json.status, (m.get(it.json.status) || 0) + 1)
return [{json: {s: [...s], size: s.size, counts: Object.fromEntries(m), has: s.has("b")}}]
