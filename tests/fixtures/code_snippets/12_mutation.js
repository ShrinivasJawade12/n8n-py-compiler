for (const item of $input.all()) {
  item.json.processed = true
  item.json.count = (item.json.count || 0) + 1
  delete item.json.data
}
return $input.all()
