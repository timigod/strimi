/**
 * Gives a copy of a font a name of its own. No device has a font by that name,
 * so words drawn in its letters can only have used the file from the video.
 */

const u16 = (...values) => Buffer.concat(values.map((value) => {
  const bytes = Buffer.alloc(2)
  bytes.writeUInt16BE(value & 0xffff)
  return bytes
}))
const u32 = (...values) => Buffer.concat(values.map((value) => {
  const bytes = Buffer.alloc(4)
  bytes.writeUInt32BE(value >>> 0)
  return bytes
}))
const padded = (bytes) => Buffer.concat([bytes, Buffer.alloc((4 - (bytes.length % 4)) % 4)])

function checksum(bytes) {
  let sum = 0
  const all = padded(bytes)
  for (let at = 0; at < all.length; at += 4) sum = (sum + all.readUInt32BE(at)) >>> 0
  return sum
}

function nameTable(family, style) {
  const names = [[1, family], [2, style], [4, `${family} ${style}`], [6, `${family.replaceAll(' ', '')}-${style}`]]
  const strings = names.map(([, text]) => Buffer.from(text, 'utf16le').swap16())
  let offset = 0
  const records = names.map(([id], index) => {
    const record = u16(3, 1, 0x409, id, strings[index].length, offset)
    offset += strings[index].length
    return record
  })
  return Buffer.concat([u16(0, names.length, 6 + 12 * names.length), ...records, ...strings])
}

export function renameFont(file, family, style) {
  const count = file.readUInt16BE(4)
  const tables = Array.from({ length: count }, (_, index) => {
    const at = 12 + 16 * index
    const start = file.readUInt32BE(at + 8)
    const tag = file.toString('latin1', at, at + 4)
    return [tag, tag === 'name' ? nameTable(family, style) : Buffer.from(file.subarray(start, start + file.readUInt32BE(at + 12)))]
  })
  // The checksum of the whole file is worked out with its own field empty.
  tables.find(([tag]) => tag === 'head')[1].writeUInt32BE(0, 8)
  let at = 12 + 16 * count
  const directory = tables.map(([tag, body]) => {
    const entry = Buffer.concat([Buffer.from(tag, 'latin1'), u32(checksum(body), at, body.length)])
    at += padded(body).length
    return entry
  })
  const font = Buffer.concat([file.subarray(0, 12), ...directory, ...tables.map(([, body]) => padded(body))])
  const head = directory[tables.findIndex(([tag]) => tag === 'head')].readUInt32BE(8)
  font.writeUInt32BE((0xb1b0afba - checksum(font)) >>> 0, head + 8)
  return font
}
