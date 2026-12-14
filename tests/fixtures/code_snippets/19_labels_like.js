const groups = {}
for (const it of items) {
  const k = it.json.status || "none"
  ;(groups[k] = groups[k] || []).push(it.json.id)
}
const counts = {}
for (const k in groups) counts[k] = groups[k].length
return Object.keys(groups).map(k => ({json: {k, ids: groups[k], n: counts[k]}}))
