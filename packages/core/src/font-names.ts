/** Reads what a font file calls itself, which is how a styled subtitle asks for it. */

export interface FontNames {
  /** Every family or full name it answers to. */
  families: string[]
  /** Numeric weight and slant are available even with localized style names. */
  weight?: number
  slant?: 'normal' | 'italic' | 'oblique'
  bold: boolean
  italic: boolean
}

const FONT = new Set([0x00010000, 0x4f54544f, 0x74727565])
const NAME_TABLE = 0x6e616d65
const FAMILY = 1
const SUBFAMILY = 2
const FULL = 4
const TYPOGRAPHIC_FAMILY = 16

// Bytes 128 to 255 in Macintosh Roman order.
const MAC_ROMAN = '\u00c4\u00c5\u00c7\u00c9\u00d1\u00d6\u00dc\u00e1\u00e0\u00e2\u00e4\u00e3\u00e5\u00e7\u00e9\u00e8\u00ea\u00eb\u00ed\u00ec\u00ee\u00ef\u00f1\u00f3\u00f2\u00f4\u00f6\u00f5\u00fa\u00f9\u00fb\u00fc\u2020\u00b0\u00a2\u00a3\u00a7\u2022\u00b6\u00df\u00ae\u00a9\u2122\u00b4\u00a8\u2260\u00c6\u00d8\u221e\u00b1\u2264\u2265\u00a5\u00b5\u2202\u2211\u220f\u03c0\u222b\u00aa\u00ba\u03a9\u00e6\u00f8\u00bf\u00a1\u00ac\u221a\u0192\u2248\u2206\u00ab\u00bb\u2026\u00a0\u00c0\u00c3\u00d5\u0152\u0153\u2013\u2014\u201c\u201d\u2018\u2019\u00f7\u25ca\u00ff\u0178\u2044\u20ac\u2039\u203a\ufb01\ufb02\u2021\u00b7\u201a\u201e\u2030\u00c2\u00ca\u00c1\u00cb\u00c8\u00cd\u00ce\u00cf\u00cc\u00d3\u00d4\uf8ff\u00d2\u00da\u00db\u00d9\u0131\u02c6\u02dc\u00af\u02d8\u02d9\u02da\u00b8\u02dd\u02db\u02c7'

/** Collection offsets are absolute, including tables shared by several faces. */
export function* fontFaces(file: ArrayBuffer): Generator<ArrayBuffer> {
  const source = new DataView(file)
  if (source.getUint32(0) !== 0x74746366) {
    yield file
    return
  }
  const offsets = new DataView(file, 12, source.getUint32(8) * 4)
  for (let i = 0; i < offsets.byteLength; i += 4) {
    const start = offsets.getUint32(i)
    const count = source.getUint16(start + 4)
    const header = new Uint8Array(file, start, 12 + count * 16)
    let length = header.length
    const tables = Array.from({ length: count }, (_, index) => {
      const entry = 12 + index * 16
      const bytes = new Uint8Array(file, source.getUint32(start + entry + 8), source.getUint32(start + entry + 12))
      const offset = length
      length += Math.ceil(bytes.length / 4) * 4
      return { entry, bytes, offset }
    })
    // Do not let overlapping table references amplify the attachment.
    if (length > file.byteLength) throw new RangeError('Invalid font size')
    const face = new Uint8Array(length)
    face.set(header)
    const view = new DataView(face.buffer)
    for (const { entry, bytes, offset } of tables) {
      view.setUint32(entry + 8, offset)
      face.set(bytes, offset)
    }
    const head = tables.find(({ entry }) => view.getUint32(entry) === 0x68656164)
    if (head) {
      // A collection has no standalone checksum adjustment.
      view.setUint32(head.offset + 8, 0)
      let sum = 0
      for (let word = 0; word < length; word += 4) sum += view.getUint32(word)
      view.setUint32(head.offset + 8, 0xb1b0afba - sum)
    }
    yield face.buffer
  }
}

/** The first face's names. Use fontFaces to register each face separately. */
export function fontNames(file: ArrayBuffer): FontNames | undefined {
  try {
    for (const face of fontFaces(file)) return read(new DataView(face))
    return undefined
  } catch (error) {
    // A length or an offset in the file points outside it.
    if (error instanceof RangeError) return undefined
    throw error
  }
}

function read(view: DataView): FontNames | undefined {
  if (!FONT.has(view.getUint32(0))) return undefined
  const tables = Array.from({ length: view.getUint16(4) }, (_, index) => 12 + index * 16)
  // Without a name table this points past the end, which has no answer either.
  const entry = tables.find((at) => view.getUint32(at) === NAME_TABLE) ?? view.byteLength
  const table = view.getUint32(entry + 8)
  const strings = table + view.getUint16(table + 4)
  const names = Array.from({ length: view.getUint16(table + 2) }, (_, index) => {
    const at = table + 6 + index * 12
    // Names for old Macs use one byte a letter. All others use two.
    const platform = view.getUint16(at)
    const wide = platform !== 1
    const start = strings + view.getUint16(at + 10)
    let text = ''
    for (let from = 0; from < view.getUint16(at + 8); from += wide ? 2 : 1) {
      if (wide) text += String.fromCharCode(view.getUint16(start + from))
      else {
        const byte = view.getUint8(start + from)
        text += byte < 128 ? String.fromCharCode(byte) : MAC_ROMAN[byte - 128]
      }
    }
    return { id: view.getUint16(at + 6), text, wide }
  }).sort((a, b) => Number(b.wide) - Number(a.wide))
  const styles = names.filter(({ id }) => id === SUBFAMILY)
  const style = styles.filter(({ wide }) => wide === styles[0]!.wide)
  const families = [...new Set(names.filter(({ id }) => id === FAMILY || id === FULL || id === TYPOGRAPHIC_FAMILY).map(({ text }) => text))]
  // The OS/2 table records usWeightClass and fsSelection for this exact face.
  const metrics = tables.find((at) => view.getUint32(at) === 0x4f532f32)
  if (metrics && view.getUint32(metrics + 12) >= 64) {
    const offset = view.getUint32(metrics + 8)
    const weight = view.getUint16(offset + 4)
    const selection = view.getUint16(offset + 62)
    const slant = selection & 1 ? 'italic' : selection & 512 ? 'oblique' : 'normal'
    return { families, weight, slant, bold: weight >= 700, italic: slant !== 'normal' }
  }
  return {
    families,
    bold: style.some(({ text }) => /bold/i.test(text)),
    italic: style.some(({ text }) => /italic|oblique/i.test(text)),
  }
}
