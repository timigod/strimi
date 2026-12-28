/**
 * Makes a small TrueType font in which every printable character is a solid
 * block. A subtitle drawn as blocks can only have used this font, which is how
 * the browser checks tell an attached font from a fallback.
 */

const FAMILY = 'Strimi Blocks'
const FIRST = 33
const LAST = 126
const UNITS = 1000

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

export function blockFont() {
  // Glyph 0 is "missing", 1 is the space, and 2 is the block.
  const box = (left, bottom, right, top) => Buffer.concat([
    u16(1, left, bottom, right, top),
    u16(3, 0),
    Buffer.from([1, 1, 1, 1]),
    u16(left, 0, right - left, 0),
    u16(bottom, top - bottom, 0, bottom - top),
  ])
  const missing = padded(box(100, 0, 400, 700))
  const block = padded(box(40, 0, 560, 700))
  const glyf = Buffer.concat([missing, block])
  const loca = u32(0, missing.length, missing.length, glyf.length)

  const cmapBody = Buffer.concat([
    u16(4, 0, 0, 6, 4, 1, 2),
    u16(32, LAST, 0xffff),
    u16(0),
    u16(32, FIRST, 0xffff),
    u16(1 - 32, 0, 1),
    // The block range reads its glyph from the list below: two entries away.
    u16(0, 4, 0),
    u16(...Array(LAST - FIRST + 1).fill(2)),
  ])
  cmapBody.writeUInt16BE(cmapBody.length, 2)
  const cmap = Buffer.concat([u16(0, 1, 3, 1), u32(12), cmapBody])

  const names = [[1, FAMILY], [2, 'Regular'], [4, FAMILY], [6, FAMILY.replace(' ', '-')]]
  const strings = names.map(([, text]) => Buffer.from(text, 'utf16le').swap16())
  let offset = 0
  const records = names.map(([id], index) => {
    const record = u16(3, 1, 0x409, id, strings[index].length, offset)
    offset += strings[index].length
    return record
  })
  const name = Buffer.concat([u16(0, names.length, 6 + 12 * names.length), ...records, ...strings])

  const head = Buffer.concat([
    u32(0x10000, 0x10000, 0, 0x5f0f3cf5), u16(3, UNITS), Buffer.alloc(16), u16(0, 0, 600, 700), u16(0, 8, 2, 1, 0),
  ])
  const os2 = Buffer.concat([
    u16(4, 600, 400, 5, 0), Buffer.alloc(20), u16(0), Buffer.alloc(10), u32(1, 0, 0, 0), Buffer.from('STRM'),
    u16(0x40, 32, LAST, 800, -200, 0, 800, 200), u32(1, 0), u16(500, 700, 0, 32, 1),
  ])
  const tables = {
    'OS/2': os2,
    cmap,
    glyf,
    head,
    hhea: Buffer.concat([u32(0x10000), u16(800, -200, 0, 600, 0, 0, 600, 1, 0, 0), Buffer.alloc(8), u16(0, 3)]),
    hmtx: u16(600, 100, 600, 0, 600, 40),
    loca,
    maxp: Buffer.concat([u32(0x10000), u16(3, 4, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0)]),
    name,
    post: Buffer.concat([u32(0x30000, 0), u16(-100, 50), u32(1, 0, 0, 0, 0)]),
  }
  const entries = Object.entries(tables)
  const directory = []
  const bodies = []
  let at = 12 + 16 * entries.length
  for (const [tag, body] of entries) {
    directory.push(Buffer.from(tag), u32(checksum(body), at, body.length))
    bodies.push(padded(body))
    at += padded(body).length
  }
  const font = Buffer.concat([
    u32(0x10000), u16(entries.length, 128, 3, entries.length * 16 - 128), ...directory, ...bodies,
  ])
  const headAt = font.indexOf(head)
  font.writeUInt32BE((0xb1b0afba - checksum(font)) >>> 0, headAt + 8)
  return font
}
