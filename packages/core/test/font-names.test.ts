import { describe, expect, it } from 'vitest'
import { fontNames } from '../src/font-names.ts'

type Name = [platform: number, id: number, text: string]

const u16 = (value: number): number[] => [value >> 8, value & 255]
const u32 = (value: number): number[] => [...u16(value >>> 16), ...u16(value & 0xffff)]
const ascii = (text: string): number[] => [...text].map((letter) => letter.charCodeAt(0))

/** A font file with a name table and nothing that could be drawn. */
function font(names: Name[], { kind = 0x00010000, tag = 'name' } = {}): number[] {
  const strings = names.map(([platform, , text]) => (platform === 1 ? ascii(text) : [...text].flatMap((letter) => u16(letter.charCodeAt(0)))))
  let offset = 0
  const records = names.flatMap(([platform, id], index) => {
    const { length } = strings[index] as number[]
    offset += length
    return [...u16(platform), ...u16(1), ...u16(0), ...u16(id), ...u16(length), ...u16(offset - length)]
  })
  const table = [...u16(0), ...u16(names.length), ...u16(6 + records.length), ...records, ...strings.flat()]
  const start = 12 + 2 * 16
  return [
    ...u32(kind), ...u16(2), ...u16(0), ...u16(0), ...u16(0),
    ...ascii('cmap'), ...u32(0), ...u32(0), ...u32(0),
    ...ascii(tag), ...u32(0), ...u32(start), ...u32(table.length),
    ...table,
  ]
}
const read = (bytes: number[]) => fontNames(new Uint8Array(bytes).buffer)

describe('what a font calls itself', () => {
  it('reads each name once, in both ways of writing them', () => {
    const names: Name[] = [[3, 1, 'Strimi Sign'], [1, 1, 'Strimi Sign'], [3, 4, 'Strimi Sign Bold'], [3, 16, '\u6f22\u5b57'], [3, 6, 'StrimiSign'], [1, 4, 'Caf\u00e9'], [3, 2, 'Regular']]
    expect(read(font(names))).toEqual({
      families: ['Strimi Sign', 'Strimi Sign Bold', '\u6f22\u5b57', 'Caf\u00e9'], bold: false, italic: false,
    })
  })
  it.each([
    ['Bold', true, false], ['Italic', false, true], ['Bold Oblique', true, true], ['Regular', false, false],
  ])('knows that %s is a style', (style, bold, italic) => {
    expect(read(font([[3, 1, 'Bold Italic Oblique'], [3, 2, style]]))).toMatchObject({ bold, italic })
  })
  it('finds the style among its names in other languages', () => {
    expect(read(font([[3, 1, 'A'], [3, 2, 'Bold Italic'], [3, 2, 'Fett Kursiv']]))).toMatchObject({ bold: true, italic: true })
  })
  it('reads every kind of plain font', () => {
    for (const kind of [0x00010000, 0x4f54544f, 0x74727565]) expect(read(font([[3, 1, 'A']], { kind }))?.families).toEqual(['A'])
  })
  it('has no answer for anything else', () => {
    expect(read(font([[3, 1, 'A']], { kind: 0x774f4632 }))).toBeUndefined()
    expect(read(font([[3, 1, 'A']], { tag: 'post' }))).toBeUndefined()
    expect(read([])).toBeUndefined()
    expect(read(font([[3, 1, 'Cut off']]).slice(0, -2))).toBeUndefined()
  })
  it('does not hide a mistake of its own', () => {
    expect(() => fontNames(undefined as unknown as ArrayBuffer)).toThrow(TypeError)
  })
})
