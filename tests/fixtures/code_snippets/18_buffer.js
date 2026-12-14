const b = Buffer.from("hello world").toString("base64")
return [{json: {b, back: Buffer.from(b, "base64").toString(), hex: Buffer.from("AB").toString("hex"), a: btoa("hi"), d: atob("aGk=")}}]
