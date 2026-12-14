return items.map(({json}) => {
  let label
  switch (json.status) {
    case "open": label = "O"
    case "pending": label = (label || "") + "P"; break
    case "closed": label = "C"; break
    default: label = "?"
  }
  return {json: {label}}
})
