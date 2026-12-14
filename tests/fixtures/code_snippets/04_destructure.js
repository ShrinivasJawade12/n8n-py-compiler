const out = []
for (const { json: { name, tags = [], ...rest } } of items) {
  const [first = "none", ...others] = tags
  out.push({ json: { name, first, others, keys: Object.keys(rest).length } })
}
return out
