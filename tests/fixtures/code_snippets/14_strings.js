const s = "  Hello, World  "
return [{json: {t: s.trim(), p: "7".padStart(3, "0"), sl: s.slice(-7, -2), sub: s.substring(5, 2), inc: s.includes("World"), r: "ab".repeat(3), sp: "a-b-c".split("-", 2), ra: "a.b.c".replaceAll(".", "/"), ch: "abc".charCodeAt(1), at: "abc".at(-1), lc: "x".localeCompare("y"), tpl: `${1+1}-${[1,2]}-${null}`}}]
