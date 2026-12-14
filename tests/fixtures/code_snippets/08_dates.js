const d = new Date("2024-01-31T10:00:00Z")
d.setMonth(1)
const e = new Date(Date.UTC(2024, 0, 1))
return [{json: {iso: d.toISOString(), day: d.getDay(), diff: (d - e) / 86400000, y: e.getFullYear(), t: e.getTime()}}]
