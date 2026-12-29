import { describe, expect, it } from 'vitest'
import { cssColour, parseAss } from '../src/ass.ts'
import type { AssCue, AssSpan } from '../src/ass.ts'

const STYLE_COLUMNS = 'Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV'
const EVENT_COLUMNS = 'Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text'
const file = (events: string[], { info = '', styles = [] as string[] } = {}): string => `[Script Info]
${info}
[V4+ Styles]
Format: ${STYLE_COLUMNS}
Style: Default,Gill,20,&H00FFFFFF,&H0,&H00102030,&H80000000,0,0,1,2,1,2,11,12,13
Style: Sign,@Futura,40,&H00FF8040,&H0,&H00000000,&H00000000,-1,1,3,0,0,8,1,2,3
${styles.join('\n')}
[Events]
Format: ${EVENT_COLUMNS}
${events.join('\n')}
`
const line = (text: string, style = 'Default'): string => `Dialogue: 0,0:00:01.00,0:00:02.50,${style},,0,0,0,,${text}`
const cue = (text: string, style?: string): AssCue => parseAss(file([line(text, style)])).cues[0] as AssCue
const spans = (text: string, style?: string): AssSpan[] => cue(text, style).lines.flat()
const words = (text: string): string[] => spans(text).map((span) => span.text)
/** The look of the last words, after everything before them has been applied. */
const look = (tags: string, style?: string): AssSpan => spans(`{${tags}}x`, style).at(-1) as AssSpan

describe('the file', () => {
  it('reads a line with its style', () => {
    expect(parseAss(file([line('Hello, you')])).cues).toEqual([{
      startMs: 1000, endMs: 2500, layer: 0, alignment: 2, at: undefined, marginL: 11, marginR: 12, marginV: 13, boxed: false,
      lines: [[{
        text: 'Hello, you', font: 'Gill', size: 20, bold: false, italic: false, fill: 0xffffff, outlineColour: 0x102030,
        shadowColour: 0x80000000, outline: 2, shadow: 1,
      }]],
    }])
    expect(cue('x', 'Sign')).toMatchObject({ alignment: 8, boxed: true, marginL: 1, marginR: 2, marginV: 3 })
    expect(look('', 'Sign')).toMatchObject({ font: 'Futura', size: 40, bold: true, italic: true, fill: 0xff8040, outline: 0, shadow: 0 })
  })
  it('knows the size it was written for', () => {
    const size = (info: string) => {
      const { width, height } = parseAss(file([], { info }))
      return [width, height]
    }
    expect(size('PlayResX: 640\nPlayResY: 360')).toEqual([640, 360])
    expect(size('playresx: 1280')).toEqual([1280, 960])
    expect(size('PlayResY: 480')).toEqual([640, 480])
    expect(size('PlayResX: 0\nPlayResY: x')).toEqual([384, 288])
    expect(size('; PlayResX: 640')).toEqual([384, 288])
  })
  it('says when lines are broken by hand', () => {
    const wraps = (info: string) => parseAss(file([], { info })).wraps
    expect([wraps(''), wraps('WrapStyle: 0'), wraps('WrapStyle: 2 ')]).toEqual([true, true, false])
  })
  it('reads old line endings, headings in any case, and values with a colon', () => {
    const text = file([line('One: two')]).replaceAll('\n', '\r\n').replace('[Events]', '  [EVENTS]').replace('Dialogue:', '  Dialogue:')
    expect(parseAss(text).cues[0]?.lines[0]?.[0]?.text).toBe('One: two')
  })
  it('is not misled by brackets, spaces or lines out of place', () => {
    expect(parseAss(file([], { info: 'Title: [Draft] one\nPlayResX: 640' })).width).toBe(640)
    expect(parseAss('  [Script Info]\nPlayResX: 640').width).toBe(640)
    expect(parseAss(`Style: Early,Optima\nDialogue: early\n${file([line('x')])}`).cues).toHaveLength(1)
    expect(parseAss(file([line('x', ' Sign ')])).cues[0]?.alignment).toBe(8)
  })
  it('keeps no key from outside its section', () => {
    const text = `[Notes]\nPlayResX: 999\n${file([])}`
    expect(parseAss(text).width).toBe(384)
    expect(parseAss(`${file([], { info: 'PlayResX: 640' })}\nPlayResX: 5`).width).toBe(640)
  })
  it('puts lower layers first and keeps the order within one', () => {
    const at = (layer: number, text: string) => line(text).replace('0,', `${layer},`)
    const { cues } = parseAss(file([at(2, 'c'), at(0, 'a'), at(2, 'd'), at(1, 'b')]))
    expect(cues.map((one) => [one.layer, one.lines[0]?.[0]?.text])).toEqual([[0, 'a'], [1, 'b'], [2, 'c'], [2, 'd']])
  })
  it('drops lines with no length, no words, or only a comment', () => {
    const backwards = line('x').replace('0:00:02.50', '0:00:01.00')
    expect(parseAss(file([backwards, line(''), line('{note} '), line('a').replace('Dialogue', 'Comment')])).cues).toEqual([])
    expect(parseAss('').cues).toEqual([])
  })
  it('reads hours and hundredths', () => {
    const { cues } = parseAss(file([line('x').replace('0:00:01.00', '1:02:03.45').replace('0:00:02.50', '1:02:03.46')]))
    expect(cues[0]).toMatchObject({ startMs: 3_723_450, endMs: 3_723_460 })
  })
  it('makes do with a file that leaves things out', () => {
    const { cues } = parseAss('[Events]\nFormat: Start, End, Text\nDialogue: 0:00:00.00,0:00:01.00,Hi, there')
    expect(cues).toEqual([{
      startMs: 0, endMs: 1000, layer: 0, alignment: 2, at: undefined, marginL: 10, marginR: 10, marginV: 10, boxed: false,
      lines: [[{
        text: 'Hi, there', font: 'Arial', size: 18, bold: false, italic: false, fill: 0xffffff, outlineColour: 0,
        shadowColour: 0, outline: 2, shadow: 0,
      }]],
    }])
    expect(parseAss('[Events]\nFormat: Start, End, Style\nDialogue: 0:00:00.00,0:00:01.00,x').cues).toEqual([])
    expect(parseAss('[Events]\nFormat: Text, Start, End\nDialogue: x').cues).toEqual([])
  })
})

describe('styles', () => {
  it('finds one with or without its stars, in any case, and falls back to the default', () => {
    const styles = ['Style: **Main,Optima,30,&H0,&H0,&H0,&H0,0,0,1,0,0,2,0,0,0']
    const font = (style: string) => parseAss(file([line('x', style)], { styles })).cues[0]?.lines[0]?.[0]?.font
    expect([font('Main'), font('*main'), font('MAIN'), font('Nope'), font('Ma*in')]).toEqual(['Optima', 'Optima', 'Optima', 'Gill', 'Gill'])
  })
  it('lets a line set its own margins', () => {
    const own = parseAss(file([line('x').replace(',,0,0,0,,', ',,21,0,23,,')])).cues[0]
    expect(own).toMatchObject({ marginL: 21, marginR: 12, marginV: 23 })
  })
  it('reads the older kind, with its own numbers for places', () => {
    const places = [1, 2, 3, 5, 6, 7, 9, 10, 11].map((place) => {
      const text = `[V4 Styles]\nFormat: Name, PrimaryColour, TertiaryColour, OutlineColour, Alignment\nStyle: Default,255,65280,7,${place}\n[Events]\nFormat: Start, End, Style, Text\nDialogue: 0:00:00.00,0:00:01.00,Default,x`
      return parseAss(text).cues[0]
    })
    expect(places.map((one) => one?.alignment)).toEqual([1, 2, 3, 7, 8, 9, 4, 5, 6])
    expect(places[0]?.lines[0]?.[0]).toMatchObject({ fill: 255, outlineColour: 65_280 })
  })
})

describe('colours', () => {
  it('turns blue, green, red and see-through around for CSS', () => {
    expect(cssColour(0x00112233)).toBe('rgb(51 34 17 / 100%)')
    expect(cssColour(0xff0000ff)).toBe('rgb(255 0 0 / 0%)')
    expect(cssColour(0x80ff0000)).toBe('rgb(0 0 255 / 50%)')
  })
  it('sets each one, keeps how solid it was, and puts it back', () => {
    expect(look('\\c&H0000FF&').fill).toBe(0xff)
    expect(look('\\1c&HFF0000&').fill).toBe(0xff0000)
    expect(look('\\1c&h00ff00&')).toMatchObject({ fill: 0xff00, outlineColour: 0x102030 })
    expect(look('\\3c&H0000FF&')).toMatchObject({ fill: 0xffffff, outlineColour: 0xff, shadowColour: 0x80000000 })
    expect(look('\\4c&HFF0000FF&').shadowColour).toBe(0x800000ff)
    expect(look('\\c&HFF&\\c').fill).toBe(0xffffff)
    expect(look('\\3c&HFF&\\3c').outlineColour).toBe(0x102030)
  })
  it('makes words see-through, all of it or one part', () => {
    expect(look('\\alpha&HFF&')).toMatchObject({ fill: 0xffffffff, outlineColour: 0xff102030, shadowColour: 0xff000000 })
    expect(look('\\alpha&HFF&\\alpha')).toMatchObject({ fill: 0xffffff, outlineColour: 0x102030, shadowColour: 0x80000000 })
    expect(look('\\1a&H40&')).toMatchObject({ fill: 0x40ffffff, outlineColour: 0x102030 })
    expect(look('\\3a&H40&').outlineColour).toBe(0x40102030)
    expect(look('\\4a&H40&\\4a').shadowColour).toBe(0x80000000)
  })
})

describe('words', () => {
  it('breaks lines, and keeps an empty one between two others', () => {
    expect(cue('a\\Nb').lines.map((one) => one.map((span) => span.text))).toEqual([['a'], ['b']])
    expect(cue('a\\N\\Nb').lines).toHaveLength(3)
    expect(words('a\\nb\\hc')).toEqual(['a', ' ', 'b', '\u00a0', 'c'])
  })
  it('keeps its own look for every part', () => {
    expect(spans('a {\\i1}b{\\i0} c').map(({ text, italic }) => [text, italic])).toEqual([['a ', false], ['b', true], [' c', false]])
  })
  it('skips drawings and carries on after them', () => {
    expect(words('{\\p1}m 0 0 l 10 10\\N{\\p0}x')).toEqual(['x'])
    expect(words('{\\p2}m 0 0{\\p}x')).toEqual(['x'])
  })
  it('shows a bracket that is never closed', () => expect(words('a {b')).toEqual(['a {b']))
})

describe('tags', () => {
  it('places a line once, by hand', () => {
    expect(cue('{\\pos(320,40.5)}x').at).toEqual({ x: 320, y: 40.5 })
    expect(cue('{\\pos( -5 , 6 )\\pos(1,2)}x').at).toEqual({ x: -5, y: 6 })
    expect(cue('{\\move(10,20,300,400,0,500)}x').at).toEqual({ x: 10, y: 20 })
    expect(cue('{\\pos(7)}x').at).toBeUndefined()
    expect(cue('{\\pos7(1,2)}x').at).toBeUndefined()
    expect(cue('{\\pos}x').at).toBeUndefined()
  })
  it('turns a line to any side', () => {
    for (let place = 1; place <= 9; place += 1) expect(cue(`{\\an${place}}x`).alignment).toBe(place)
    expect([cue('{\\a6}x').alignment, cue('{\\a10}x').alignment, cue('{\\a1\\a}x').alignment]).toEqual([8, 5, 2])
    expect(cue('{\\an7\\an}x', 'Sign').alignment).toBe(8)
  })
  it.each([
    ['\\fs32', { size: 32 }], ['\\fs32\\fs', { size: 20 }], ['\\fs0', { size: 20 }], ['\\fs 32', { size: 32 }],
    ['\\fscx200\\fscy50\\fsp4', { size: 20 }],
    ['\\b1', { bold: true }], ['\\b1\\b0', { bold: false }], ['\\b700', { bold: true }], ['\\b600', { bold: true }],
    ['\\b400', { bold: false }], ['\\b100', { bold: false }], ['\\b99', { bold: true }], ['\\b1\\b', { bold: false }],
    ['\\i1', { italic: true }], ['\\i1\\i', { italic: false }],
    ['\\bord4.5', { outline: 4.5, bold: false }], ['\\bord4\\bord', { outline: 2 }],
    ['\\shad3', { shadow: 3 }], ['\\shad3\\shad', { shadow: 1 }],
    ['\\blur2\\be1\\iclip(1,2,3,4)\\clip(1,2,3,4)\\frz30\\k20\\fad(100,200)\\q2', { bold: false, italic: false, size: 20 }],
    ['\\fnComic Neue', { font: 'Comic Neue' }], ['\\fn@Mincho', { font: 'Mincho' }], ['\\fnX\\fn', { font: 'Gill' }],
    ['\\fn A@B ', { font: 'A@B' }], ['\\fnX\\t(\\fs9)', { font: 'X' }],
    ['\\rSign', { font: 'Futura', size: 40 }], ['\\fs9\\r', { size: 20 }], ['\\fs9\\rNope', { size: 9 }],
    ['\\fs72\\b1\\1c&H0000FF00&\\rnd8\\rndx\\rndy\\rndz', { size: 72, bold: true, fill: 0xff00 }],
  ])('reads %s', (tags, expected) => expect(look(tags)).toMatchObject(expected))
  it('puts back what the style says, and not a plain default', () => {
    expect(look('\\b0\\i0\\b\\i', 'Sign')).toMatchObject({ bold: true, italic: true })
  })
  it('leaves out changes over time, with everything inside them', () => {
    expect(look('\\t(0,500,\\fs90\\clip(1,2,3,4)\\b1)\\i1')).toMatchObject({ size: 20, bold: false, italic: true })
    expect(look('\\t(\\fs90')).toMatchObject({ size: 20 })
    expect(look('\\t(\\fs90)\\t(\\b1)')).toMatchObject({ size: 20, bold: false })
  })
  it('needs the backslash', () => expect(look('fs90 i1\\b1')).toMatchObject({ size: 20, italic: false, bold: true }))
})
