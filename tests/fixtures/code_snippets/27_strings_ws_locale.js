const w = " x﻿".trim()
const sorted = ["b", "A", "a", "B", "é", "e"].sort((x, y) => x.localeCompare(y))
let rep; try { "x".repeat(-1) } catch (e) { rep = e.name }
return [{json: {w, wl: w.length, keep: "\u001cx".trim().length, sorted, rep, er: "aaa".replace(/a*?/g, "-"), sp: "a1b22c".split(/\d+/), m: "xaxbx".match(/x*/g)}}]
