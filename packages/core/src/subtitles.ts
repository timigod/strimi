/** How subtitles look, which way each kind is drawn, and reading caption files. */

export type SubtitleSize = 'S' | 'M' | 'L' | 'XL'
export type SubtitleWeight = 'regular' | 'bold'
export type SubtitleBackdrop = 'shadow' | 'pill'
export type Theme = 'dark' | 'light' | 'system'

export interface SubtitleStyle {
  size: SubtitleSize
  weight: SubtitleWeight
  backdrop: SubtitleBackdrop
  /** How far above the bottom of the picture, in percent of its height. */
  lift: number
}

/** The same shape as `Preferences` in the server's `preferences.rs`. */
export interface Preferences {
  autoPlayNext: boolean
  theme: Theme
  subtitles: SubtitleStyle
}

export const DEFAULT_PREFERENCES: Preferences = {
  autoPlayNext: true,
  theme: 'system',
  subtitles: { size: 'M', weight: 'regular', backdrop: 'shadow', lift: 4 },
}

export const SUBTITLE_SIZES = ['S', 'M', 'L', 'XL'] as const
export const MAX_LIFT = 30
/** Warm white at about 85%, so it does not glare over an HDR picture. */
export const SUBTITLE_COLOUR = '#e8e6df'

/** Share of the picture's height, so a phone and a television look alike. */
const SIZE_OF_PICTURE = { S: 0.042, M: 0.054, L: 0.068, XL: 0.086 } as const
const SMALLEST_PX = { S: 13, M: 16, L: 20, XL: 25 } as const

/** Custom properties for the subtitle stage, over a picture this many pixels high. */
export function subtitleVariables(style: SubtitleStyle, pictureHeight: number): Record<string, string> {
  const px = Math.max(SMALLEST_PX[style.size], pictureHeight * SIZE_OF_PICTURE[style.size])
  const lift = Math.min(MAX_LIFT, Math.max(0, style.lift))
  return {
    '--sub-size': `${Math.round(px * 10) / 10}px`,
    '--sub-weight': style.weight === 'bold' ? '700' : '500',
    // In pixels, because a percentage in CSS padding is a share of the width.
    '--subtitle-lift-px': `${Math.round(pictureHeight * lift) / 100}px`,
  }
}

export type SubtitleKind = 'text' | 'styled' | 'image'

export interface SubtitleTrack {
  index: number
  label: string
  language: string | null
  kind: SubtitleKind
  isDefault: boolean
  url: string | null
  captionsUrl: string | null
}

export type SubtitlePlan =
  | { draw: 'nothing' }
  /** Strimi's own HTML stage. */
  | { draw: 'stage'; url: string }
  /** The styled renderer. `captionsUrl` is for full screen on a phone. */
  | { draw: 'styled'; url: string; captionsUrl: string | null }
  /** The server draws it into the picture, which needs a new stream. */
  | { draw: 'burn-in'; index: number }

export function planSubtitles(
  track: SubtitleTrack | undefined,
  can: { styled: boolean } = { styled: true },
): SubtitlePlan {
  if (!track) return { draw: 'nothing' }
  if (track.kind === 'image') return { draw: 'burn-in', index: track.index }
  if (track.kind === 'styled' && can.styled && track.url) {
    return { draw: 'styled', url: track.url, captionsUrl: track.captionsUrl }
  }
  const url = track.captionsUrl ?? track.url
  return url ? { draw: 'stage', url } : { draw: 'nothing' }
}

const FONT_URL = /^\/stream\/v1\/[\w/-]+\/font\.(?:ttf|otf|ttc|woff|woff2)$/

/**
 * The only fonts the styled renderer may load: signed files from this title.
 * It is never allowed to look for a font on the device or the internet.
 */
export function allowedFonts(fonts: readonly { url: string }[]): string[] {
  return fonts.map((font) => font.url).filter((url) => FONT_URL.test(url))
}

export interface CueSpan {
  text: string
  italic: boolean
  bold: boolean
}

export interface Cue {
  startMs: number
  endMs: number
  lines: CueSpan[][]
}

/** An optional name on its own line, the times, and then the words. */
const CUE = /^(?:.*\n)?\s*((?:\d+:)?\d{1,2}:\d{2}[.,]\d{1,3})\s+-->\s+((?:\d+:)?\d{1,2}:\d{2}[.,]\d{1,3}).*\n([^]*)/

/** Reads WebVTT and SRT, which differ only in things that do not matter here. */
export function parseCues(text: string): Cue[] {
  const cues: Cue[] = []
  const blocks = text.replace(/\r\n?/g, '\n').split(/\n{2,}/)
  for (const block of blocks) {
    const match = CUE.exec(block)
    if (!match) continue
    const [, start, end, body] = match as unknown as [string, string, string, string]
    const startMs = milliseconds(start)
    const endMs = milliseconds(end)
    const lines = parseBody(body)
    if (endMs > startMs && lines.length > 0) cues.push({ startMs, endMs, lines })
  }
  return cues.sort((a, b) => a.startMs - b.startMs)
}

function milliseconds(text: string): number {
  const [clock, fraction] = text.split(/[.,]/) as [string, string]
  const seconds = clock.split(':').reduce((total, part) => total * 60 + Number(part), 0)
  return seconds * 1000 + Number(fraction.padEnd(3, '0'))
}

const ENTITIES: Record<string, string> = { amp: '&', lt: '<', gt: '>', nbsp: '\u00a0', lrm: '\u200e', rlm: '\u200f' }

/** Keeps italics and bold, and turns everything else into plain text. */
function parseBody(text: string): CueSpan[][] {
  let line: CueSpan[] = []
  const lines = [line]
  let italic = 0
  let bold = 0
  for (const part of text.split(/(<[^>]*>|\{\\[^}]*\}|\n)/)) {
    if (part === '\n') {
      line = []
      lines.push(line)
      continue
    }
    // Tags and the {\...} codes some files carry are read or dropped, never shown.
    if (/^(?:<[^>]*>|\{\\)/.test(part)) {
      const change = part.startsWith('</') ? -1 : 1
      if (/^<\/?i\b/i.test(part)) italic = Math.max(0, italic + change)
      if (/^<\/?b\b/i.test(part)) bold = Math.max(0, bold + change)
      continue
    }
    const plain = part.replace(/&(\w+);/g, (whole, name: string) => ENTITIES[name] ?? whole)
    if (plain !== '') line.push({ text: plain, italic: italic > 0, bold: bold > 0 })
  }
  return lines.filter((line) => line.some((span) => span.text.trim() !== ''))
}

/** Cues on screen at `ms`. */
export function cuesAt<T extends { startMs: number; endMs: number }>(cues: readonly T[], ms: number): T[] {
  return cues.filter((cue) => cue.startMs <= ms && cue.endMs > ms)
}
