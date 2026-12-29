import { describe, expect, it } from 'vitest'
import { fontFaces, fontNames } from '../src/font-names.ts'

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
    const names: Name[] = [[3, 1, 'Strimi Sign'], [1, 1, 'Strimi Sign'], [3, 4, 'Strimi Sign Bold'], [3, 16, '\u6f22\u5b57'], [3, 6, 'StrimiSign'], [1, 4, 'Caf\x8e'], [3, 2, 'Regular']]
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
  it.each([
    [300, 0, 'normal', false, false], [600, 512, 'oblique', false, true],
    [700, 1, 'italic', true, true], [900, 32, 'normal', true, false],
  ] as const)('registers the exact weight %i and selection %i', (weight, flags, slant, bold, italic) => {
    const face = font([[3, 1, 'Sign'], [3, 2, 'Fett Kursiv']])
    face.splice(12, 16, ...ascii('OS/2'), ...u32(0), ...u32(face.length), ...u32(64))
    face.push(...u32(0), ...u16(weight), ...Array<number>(56).fill(0), ...u16(flags))
    expect(read(face)).toEqual({ families: ['Sign'], weight, slant, bold, italic })
    // The first table can have an unrelated tag and be long enough, too.
    face.splice(12, 4, ...ascii('cmap'))
    expect(read(face)).toEqual({ families: ['Sign'], bold: false, italic: false })
    face.splice(12, 4, ...ascii('OS/2'))
    face.splice(24, 4, ...u32(63))
    expect(read(face)).toEqual({ families: ['Sign'], bold: false, italic: false })
  })
  it('reads every kind of plain font', () => {
    for (const kind of [0x00010000, 0x4f54544f, 0x74727565]) expect(read(font([[3, 1, 'A']], { kind }))?.families).toEqual(['A'])
  })
  it('unpacks shared tables, aligns them and recalculates each checksum', () => {
    const collection = [
      ...ascii('ttcf'), ...u32(0x10000), ...u32(2), ...u32(20), ...u32(64),
    ]
    const faces = [font([[3, 1, 'One'], [3, 2, 'Bold']]), font([[0, 1, 'Two'], [0, 2, 'Italic']])]
    let start = 120
    for (const face of faces) {
      collection.push(...face.slice(0, 12), ...ascii('head'), ...u32(0), ...u32(108), ...u32(12),
        ...ascii('name'), ...u32(0), ...u32(start), ...face.slice(40, 44))
      start += face.length - 44
    }
    collection.push(...u32(1), ...u32(2), ...u32(3), ...faces.flatMap((face) => face.slice(44)))
    const file = new Uint8Array(collection).buffer
    const extracted = [...fontFaces(file)]
    expect(fontNames(file)?.families).toEqual(['One'])
    expect(extracted.map(fontNames)).toEqual([
      { families: ['One'], bold: true, italic: false },
      { families: ['Two'], bold: false, italic: true },
    ])
    for (const [index, face] of extracted.entries()) {
      const view = new DataView(face)
      expect(view.getUint32(20)).toBe(44)
      expect(view.getUint32(36)).toBe(56)
      expect(view.getUint32(48)).toBe(2)
      expect(view.getUint32(52)).not.toBe(3)
      expect(face.byteLength).toBe(Math.ceil((faces[index]!.length + 12) / 4) * 4)
      let sum = 0
      for (let at = 0; at < face.byteLength; at += 4) sum += view.getUint32(at)
      expect(sum >>> 0).toBe(0xb1b0afba)
    }
  })
  it('rejects truncated directories and oversized overlapping tables', () => {
    const bytes = [...ascii('ttcf'), ...u32(0), ...u32(1), ...u32(16), ...font([[3, 1, 'A']])]
    expect(read([...ascii('ttcf'), ...u32(0), ...u32(0)])).toBeUndefined()
    expect(read(bytes.slice(0, 14))).toBeUndefined()
    bytes.splice(16 + 36, 4, ...u32(60))
    expect(read(bytes)?.families).toEqual(['A'])
    expect([...fontFaces(new Uint8Array(font([])).buffer)]).toHaveLength(1)
    // A table may be reused. Even when the output fits exactly, its bytes
    // must survive unchanged if it is not the checksum-bearing head table.
    bytes.splice(16 + 24, 4, ...u32(16))
    const [unpacked] = [...fontFaces(new Uint8Array(bytes).buffer)]
    expect(new Uint8Array(unpacked!).slice(44, 60)).toEqual(new Uint8Array(bytes.slice(0, 16)))
    expect(unpacked!.byteLength).toBe(bytes.length)
    bytes.splice(16 + 24, 4, ...u32(bytes.length))
    expect(() => [...fontFaces(new Uint8Array(bytes).buffer)]).toThrow('Invalid font size')
  })
  it('decodes Macintosh Roman, keeping modern names first and preferring their style', () => {
    expect(read(font([[1, 1, 'Cin\x8ema\x80\x7f'], [1, 2, 'Bold']]))).toEqual({ families: ['CinémaÄ\x7f'], bold: true, italic: false })
    expect(read(font([[1, 1, 'Old'], [1, 2, 'Bold Italic'], [0, 1, 'Modern'], [3, 2, 'Regular']]))).toEqual({
      families: ['Modern', 'Old'], bold: false, italic: false,
    })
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
