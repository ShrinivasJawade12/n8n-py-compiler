return [{json: {r: fact(5), g: greet()}}]
function fact(n) { return n <= 1 ? 1 : n * fact(n - 1) }
function greet(name = "anon") { return `hi ${name}` }
