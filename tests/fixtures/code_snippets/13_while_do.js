let n = 0, i = 0
while (true) { if (++i > 5) break; n += i }
let k = 0
do { k++ } while (k < 3)
let x = 10; x -= 3; x *= 2; x ??= 1; let y = null; y ??= "d"; let z = 0; z ||= 5
return [{json: {n, k, x, y, z, post: i++, after: i}}]
