const fs = []
for (const x of [1, 2, 3]) fs.push(() => x * 10)
let total = 0
items.forEach(it => { total += it.json.count })
return [{json: {v: fs.map(f => f()), total}}]
