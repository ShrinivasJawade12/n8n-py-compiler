const t = $input.first().json.text
const urls = t.match(/https?:\/\/[^\s]+/g) || []
const words = t.split(/\s+/).filter(Boolean)
const m = /(?<word>\w+)\s(\w+)/.exec(t)
return [{json: {urls, n: words.length, w: m.groups.word, rep: t.replace(/(\w+) (\w+)/, "$2-$1"), test: /world/i.test(t)}}]
