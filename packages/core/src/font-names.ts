/** Reads what a font file calls itself, which is how a styled subtitle asks for it. */

export interface FontNames {
  /** Every family or full name it answers to. */
  families: string[]
  bold: boolean
  italic: boolean
}

const FONT = new Set([0x00010000, 0x4f54544f, 0x74727565])
const NAME_TABLE = 0x6e616d65
const FAMILY = 1
const SUBFAMILY = 2
const FULL = 4
const TYPOGRAPHIC_FAMILY = 16

/** Nothing for a packed font, or for bytes that are not a font at all. */
export function fontNames(file: ArrayBuffer): FontNames | undefined {
  try {
    return read(new DataView(file))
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
    const wide = view.getUint16(at) !== 1
    const start = strings + view.getUint16(at + 10)
    let text = ''
    for (let from = 0; from < view.getUint16(at + 8); from += wide ? 2 : 1) {
      text += String.fromCharCode(wide ? view.getUint16(start + from) : view.getUint8(start + from))
    }
    return { id: view.getUint16(at + 6), text }
  })
  const style = names.filter(({ id }) => id === SUBFAMILY)
  return {
    families: [...new Set(names.filter(({ id }) => id === FAMILY || id === FULL || id === TYPOGRAPHIC_FAMILY).map(({ text }) => text))],
    bold: style.some(({ text }) => /bold/i.test(text)),
    italic: style.some(({ text }) => /italic|oblique/i.test(text)),
  }
}
