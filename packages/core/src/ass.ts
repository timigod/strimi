/**
 * Reads styled subtitles (ASS and SSA) into cues that are ready to draw. It
 * covers where a line sits, its font, size, colours, weight and slant. Moving
 * and fading effects are left out: such a line is drawn still.
 */

export interface AssLook {
  font: string
  /** The height of a line, in the script's own units. */
  size: number
  bold: boolean
  italic: boolean
  /** Colours as the file has them: 0xAABBGGRR. `cssColour` turns one into CSS. */
  fill: number
  outlineColour: number
  shadowColour: number
  outline: number
  shadow: number
}

export interface AssSpan extends AssLook {
  text: string
}

export interface AssCue {
  startMs: number
  endMs: number
  layer: number
  /** As on a number pad: 1 is bottom left, 8 is top middle. */
  alignment: number
  /** Set when the line is placed by hand. The alignment says which part of it goes there. */
  at: { x: number; y: number } | undefined
  marginL: number
  marginR: number
  marginV: number
  /** Draws a box behind the words where others have an outline. */
  boxed: boolean
  lines: AssSpan[][]
}

export interface AssScript {
  width: number
  height: number
  /** On unless the script says that its lines are broken by hand. */
  wraps: boolean
  cues: AssCue[]
}

interface Style extends Pick<AssCue, 'alignment' | 'marginL' | 'marginR' | 'marginV' | 'boxed'> {
  look: AssLook
}

type Row = Record<string, string | undefined>

type Styles = Map<string | undefined, Style>

const WHITE = 0xffffff
const BLACK = 0

export function parseAss(text: string): AssScript {
  const info: Row = {}
  const styles: Styles = new Map()
  const events = new Set<Row>()
  let section: string | undefined
  let columns: string[] | undefined
  for (const line of text.split(/[\r\n]/)) {
    const heading = /^\s*\[(.+)\]/.exec(line)
    if (heading) section = (heading[1] as string).toLowerCase()
    const entry = /^\s*([^:;]+):(.*)/.exec(line)
    if (!entry) continue
    const [, key, value] = entry as unknown as [string, string, string]
    if (section === 'script info') info[key.toLowerCase()] = value
    else if (key === 'Format') columns = value.toLowerCase().split(',').map((name) => name.trim())
    else if (!columns) continue
    else if (key === 'Style') {
      const row = rowOf(columns, value)
      styles.set(named(row['name']), styleOf(row, section === 'v4 styles'))
    } else if (key === 'Dialogue') events.add(rowOf(columns, value))
  }
  const cues = [...events].map((row) => cueOf(row, styles)).filter((cue) => cue.endMs > cue.startMs && cue.lines.length > 0)
  return { ...sizeOf(info), wraps: info['wrapstyle']?.trim() !== '2', cues: cues.sort((a, b) => a.layer - b.layer) }
}

/** The last column is the text, which keeps its own commas. */
function rowOf(columns: string[], value: string): Row {
  const cells = value.split(',')
  const last = columns.length - 1
  return Object.fromEntries(columns.map((name, index) =>
    [name, index === last ? cells.slice(last).join(',') : cells[index]?.trim()]))
}

/** The size the script was written for. One side alone implies a 4:3 picture. */
function sizeOf(info: Row): { width: number; height: number } {
  const width = number(info['playresx'], 0)
  const height = number(info['playresy'], 0)
  if (width > 0) return { width, height: height > 0 ? height : (width * 3) / 4 }
  return height > 0 ? { width: (height * 4) / 3, height } : { width: 384, height: 288 }
}

/** Scripts mark their main style with stars that its lines often leave out. */
const named = (name: string | undefined): string | undefined => name?.replace(/^\*+/, '').toLowerCase()

function number(text: string | undefined, otherwise: number): number {
  const value = Number.parseFloat(String(text))
  return Number.isFinite(value) ? value : otherwise
}

/** Old scripts number the bottom, top and middle rows 1 to 3, 5 to 7 and 9 to 11. */
const FROM_OLD: Record<number, number> = { 5: 7, 6: 8, 7: 9, 9: 4, 10: 5, 11: 6 }
const fromOld = (value: number): number => FROM_OLD[value] ?? value

function styleOf(row: Row, old?: boolean): Style {
  const alignment = number(row['alignment'], 2)
  return {
    alignment: old ? fromOld(alignment) : alignment,
    marginL: number(row['marginl'], 10),
    marginR: number(row['marginr'], 10),
    marginV: number(row['marginv'], 10),
    boxed: row['borderstyle'] === '3',
    look: {
      font: family(row['fontname']),
      size: number(row['fontsize'], 18),
      bold: weight(row['bold']),
      italic: number(row['italic'], 0) !== 0,
      fill: colour(row['primarycolour'], WHITE),
      outlineColour: colour(row[old ? 'tertiarycolour' : 'outlinecolour'], BLACK),
      shadowColour: colour(row['backcolour'], BLACK),
      outline: number(row['outline'], 2),
      shadow: number(row['shadow'], 0),
    },
  }
}

/** A name that starts with @ asks for sideways letters, which are not drawn here. */
const family = (name = ''): string => name.trim().replace(/^@/, '') || 'Arial'

/** Yes is -1 or 1. From 100 up it is a font weight. */
function weight(text: string | undefined): boolean {
  const value = number(text, 0)
  return value >= 100 ? value >= 600 : value !== 0
}

/** `&HAABBGGRR`, or the same as a plain number. AA counts away from solid. */
function colour(text = '', otherwise: number): number {
  const hex = /H([0-9a-f]+)/i.exec(text)?.[1]
  const value = hex === undefined ? Number.parseInt(text, 10) : Number.parseInt(hex, 16)
  return Number.isNaN(value) ? otherwise : value >>> 0
}

export function cssColour(value: number): string {
  const part = (shift: number): number => (value >>> shift) & 255
  return `rgb(${part(0)} ${part(8)} ${part(16)} / ${Math.round((1 - part(24) / 255) * 100)}%)`
}

const recolour = (from: number, to: number): number => ((from & 0xff000000) | (to & 0xffffff)) >>> 0
const fade = (from: number, alpha: number): number => ((from & 0xffffff) | (alpha << 24)) >>> 0

const clock = (text: string | undefined): number =>
  Math.round(String(text).split(':').reduce((total, part) => total * 60 + Number(part), 0) * 1000)

function cueOf(row: Row, styles: Styles): AssCue {
  const style = styles.get(named(row['style'])) ?? styles.get('default') ?? styleOf({})
  const { look: base, ...seat } = style
  const margin = (name: 'marginL' | 'marginR' | 'marginV'): number => number(row[name.toLowerCase()], 0) || style[name]
  let line: AssSpan[] = []
  const cue: AssCue = {
    ...seat, startMs: clock(row['start']), endMs: clock(row['end']), layer: number(row['layer'], 0), at: undefined,
    marginL: margin('marginL'), marginR: margin('marginR'), marginV: margin('marginV'), lines: [line],
  }
  let look = base
  let drawing = false

  const apply = (tag: string): void => {
    const found = TAG.exec(tag)
    if (!found) return
    const [, plain, rest, name, value] = found as unknown as [string, string | undefined, string | undefined, string, string?]
    if (plain === 'fn') look = { ...look, font: rest ? family(rest) : base.font }
    else if (plain === 'r') look = rest ? styles.get(named(rest))?.look ?? look : base
    else if (name === 'pos' || name === 'move') {
      const place = /^\(\s*(-?[\d.]+)\s*,\s*(-?[\d.]+)/.exec(String(value))
      if (place) cue.at ??= { x: Number(place[1]), y: Number(place[2]) }
    } else if (name === 'an') cue.alignment = number(value, style.alignment)
    else if (name === 'a') cue.alignment = fromOld(number(value, 2))
    else if (name === 'fs') look = { ...look, size: number(value, 0) || base.size }
    else if (name === 'b') look = { ...look, bold: value ? weight(value) : base.bold }
    else if (name === 'i') look = { ...look, italic: value ? value !== '0' : base.italic }
    else if (name === 'bord') look = { ...look, outline: number(value, base.outline) }
    else if (name === 'shad') look = { ...look, shadow: number(value, base.shadow) }
    else if (name === 'p') drawing = number(value, 0) > 0
    else if (name === 'alpha') {
      const alpha = (part: 'fill' | 'outlineColour' | 'shadowColour'): number =>
        fade(look[part], colour(value, base[part] >>> 24))
      look = {
        ...look, fill: alpha('fill'), outlineColour: alpha('outlineColour'),
        shadowColour: alpha('shadowColour'),
      }
    } else {
      const part = ({ 3: 'outlineColour', 4: 'shadowColour' } as const)[name.charAt(0)] ?? 'fill'
      const next = name.endsWith('a') ? fade(look[part], colour(value, base[part] >>> 24)) : recolour(look[part], colour(value, base[part]))
      look = { ...look, [part]: next }
    }
  }

  for (const part of (row['text'] ?? '').split(/(\{[^}]*\}|\\[Nnh])/)) {
    if (part.startsWith('{')) part.slice(1, -1).replace(TRANSFORM, '').split('\\').slice(1).forEach(apply)
    else if (part === '\\N') cue.lines.push((line = []))
    else if (part !== '' && !drawing) line.push({ ...look, text: part === '\\n' ? ' ' : part === '\\h' ? '\u00a0' : part })
  }
  if (!cue.lines.flat().some((span) => span.text.trim() !== '')) cue.lines = []
  return cue
}

/** A change over time, with any brackets inside it. */
const TRANSFORM = /\\t\((?:[^()]|\([^()]*\))*\)?/g
/** A font or a style by name, or one of the tags above followed by its value or by nothing. */
const TAG = /^(?:(fn|r)(.*)|(pos|move|an?|fs|[134]?c|alpha|[134]a|i|b|bord|shad|p)\s*([(&\d.-].*)?)$/
