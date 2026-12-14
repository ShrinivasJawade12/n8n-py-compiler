const s = "abcabc", a = [1, 2, 1]
return [{json: {i1: s.indexOf("a", 1), i2: a.indexOf(1, 1), i3: s.startsWith("b", 1), i4: [1, 2].includes(1, 1), i5: s.indexOf("c", 5), i6: s.endsWith("b", 2), i7: s.lastIndexOf("a", 2), i8: a.lastIndexOf(1, -2), sl: s.slice(0, Infinity), at: s.at(), sub: s.substring(NaN, 2), sl2: s.slice("1"), as: a.slice("1")}}]
