const it = items[2].json
return [{json: {a: it.message?.text ?? "none", b: it.tags?.[0], c: it.nope?.x?.y, d: it.data?.items?.length ?? 0}}]
