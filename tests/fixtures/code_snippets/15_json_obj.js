const o = {b: 2, a: 1, nested: {x: [1, {y: 2}]}}
const c = JSON.parse(JSON.stringify(o))
c.nested.x[1].y = 3
const e = Object.entries(o).map(([k, v]) => `${k}=${typeof v}`)
return [{json: {o, c, e, s: JSON.stringify({a: [1, 2], u: undefined}), merged: {...o, a: 9, ...{z: 0}}, assign: Object.assign({}, {q: 1}), keys: Object.keys(o)}}]
