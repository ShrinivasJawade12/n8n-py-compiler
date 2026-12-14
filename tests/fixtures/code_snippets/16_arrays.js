const a = [5, 1, 10, 2]
const b = [...a].sort()
const c = [...a].sort((x, y) => x - y)
const d = a.slice(); d.splice(1, 2, "x", "y", "z")
return [{json: {b, c, d, r: a.reduce((s, x) => s + x, 0), f: a.find(x => x > 4), fi: a.findIndex(x => x > 100), inc: a.includes(10), j: a.join("|"), fl: [1, [2, [3]]].flat(), some: a.some(x => x > 9), ev: a.every(x => x > 0), idx: a.indexOf(2), lst: a.at(-1), un: (() => { a.unshift(0); return a.length })()}}]
