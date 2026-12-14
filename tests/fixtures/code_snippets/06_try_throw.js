const res = []
for (const it of items) {
  try {
    if (!it.json.email) throw new Error(`missing email for ${it.json.name}`)
    res.push({json: {ok: it.json.email.toLowerCase()}})
  } catch (e) {
    res.push({json: {err: e.message, name: e.name, is: e instanceof Error}})
  } finally {
    res.push({json: {done: it.json.id}})
  }
}
return res
