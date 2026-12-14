const fns = []
for (let i = 0; i < 3; i++) fns.push(() => i)
const later = []
for (let k = 0; k < 2; k++) { const v = k * 2; later.push(() => v) }
return [{json: {r: fns.map(f => f()), l: later.map(f => f())}}]
