import { describe, expect, it } from 'vitest'
import {
  allowedFonts, cuesAt, DEFAULT_PREFERENCES, parseCues, planSubtitles, SUBTITLE_COLOUR, SUBTITLE_SIZES,
  subtitleVariables,
} from '../src/subtitles.ts'
import type { SubtitleTrack } from '../src/subtitles.ts'
import shared from './default-preferences.json' with { type: 'json' }

const track = (kind: SubtitleTrack['kind'], url: string | null, captionsUrl: string | null): SubtitleTrack => ({
  index: 7, label: 'English', language: 'eng', kind, isDefault: false, url, captionsUrl,
})

describe('appearance', () => {
  it('has the same defaults as the server', () => expect(DEFAULT_PREFERENCES).toEqual(shared))
  it('is warm white', () => expect(SUBTITLE_COLOUR).toBe('#e8e6df'))
  it('grows with each size and with the picture, and stays readable on a small one', () => {
    const px = (size: (typeof SUBTITLE_SIZES)[number], height: number) =>
      Number.parseFloat(subtitleVariables({ ...DEFAULT_PREFERENCES.subtitles, size }, height)['--sub-size'] ?? '')
    for (const height of [200, 800]) {
      const sizes = SUBTITLE_SIZES.map((size) => px(size, height))
      expect(sizes).toEqual([...new Set(sizes)].sort((a, b) => a - b))
    }
    expect(px('S', 100)).toBe(13)
    expect(px('M', 1000)).toBe(54)
  })
  it('has two weights', () => {
    const weight = (value: 'regular' | 'bold') => subtitleVariables({ ...DEFAULT_PREFERENCES.subtitles, weight: value }, 500)['--sub-weight']
    expect([weight('regular'), weight('bold')]).toEqual(['500', '700'])
  })
  it('keeps the lift in range', () => {
    const lift = (value: number) => subtitleVariables({ ...DEFAULT_PREFERENCES.subtitles, lift: value }, 500)['--subtitle-lift-px']
    expect([lift(-5), lift(12), lift(99)]).toEqual(['0px', '60px', '150px'])
  })
  it('lifts by a share of the height, on a phone too', () => {
    const phone = subtitleVariables({ ...DEFAULT_PREFERENCES.subtitles, lift: 30 }, 219.375)
    expect(phone['--subtitle-lift-px']).toBe('65.81px')
  })
})

describe('choosing how to draw', () => {
  it('draws text itself, styles with the renderer, and burns pictures in', () => {
    expect(planSubtitles(undefined)).toEqual({ draw: 'nothing' })
    expect(planSubtitles(track('text', '/a.vtt', '/a.vtt'))).toEqual({ draw: 'stage', url: '/a.vtt' })
    expect(planSubtitles(track('styled', '/a.ass', '/a.vtt'))).toEqual({ draw: 'styled', url: '/a.ass', captionsUrl: '/a.vtt' })
    expect(planSubtitles(track('image', null, null))).toEqual({ draw: 'burn-in', index: 7 })
  })
  it('falls back to plain captions where the renderer cannot run', () => {
    expect(planSubtitles(track('styled', '/a.ass', '/a.vtt'), { styled: false })).toEqual({ draw: 'stage', url: '/a.vtt' })
    expect(planSubtitles(track('text', null, null))).toEqual({ draw: 'nothing' })
  })
  it('only loads signed fonts from this server', () => {
    const good = '/stream/v1/k/l/1/h/99/t/font.ttf'
    const bad = [
      'https://fonts.example/stream/v1/k/font.ttf', '//fonts.example/font.ttf', '/font.ttf',
      '/stream/v1/k/l/1/h/99/t/font.exe', '/stream/v1/../../font.ttf', `${good}?x=1`,
    ]
    const others = ['otf', 'ttc', 'woff', 'woff2'].map((kind) => ({ url: good.replace('ttf', kind) }))
    expect(allowedFonts(others)).toEqual([good.replace('ttf', 'otf'), good.replace('ttf', 'ttc')])
    expect(allowedFonts([good, ...bad].map((url) => ({ url })))).toEqual([good])
  })
})

describe('reading captions', () => {
  const vtt = '\uFEFFWEBVTT\r\n\r\nNOTE hi\r\n\r\nSTYLE\r\n::cue{}\r\n\r\nid\r\n00:01.000 --> 00:03.500 line:0\r\n<v Ada>Hello <i>there</i>\r\n&amp; you\r\n\r\n01:00:00.000 --> 01:00:01.000\r\nLate\r\n'
  it('reads WebVTT', () => {
    const cues = parseCues(vtt)
    expect(cues.map(({ startMs, endMs }) => [startMs, endMs])).toEqual([[1000, 3500], [3_600_000, 3_601_000]])
    expect(cues[0]?.lines).toEqual([
      [{ text: 'Hello ', italic: false, bold: false }, { text: 'there', italic: true, bold: false }],
      [{ text: '& you', italic: false, bold: false }],
    ])
  })
  it('reads SRT, puts it in order and drops what cannot be shown', () => {
    const srt = '2\n00:00:05,5 --> 00:00:06,000\n{\\an8}<b>B</b>\n\n1\n00:00:01,000 --> 00:00:02,000\nA <3\n\n3\n00:00:09,000 --> 00:00:08,000\nC\n\n4\n00:00:10,000 --> 00:00:11,000\n<i> </i>\n'
    const cues = parseCues(srt)
    expect(cues.map((cue) => cue.startMs)).toEqual([1000, 5500])
    expect(cues[0]?.lines[0]?.[0]?.text).toBe('A <3')
    expect(cues[1]?.lines).toEqual([[{ text: 'B', italic: false, bold: true }]])
  })
  it('reads old line endings, wide gaps and every digit', () => {
    const cues = parseCues('1\r00:00:01,125  -->  00:00:02,250\rA\r\r00:03.000 --> 00:04.000\rB')
    expect(cues.map(({ startMs, endMs }) => [startMs, endMs])).toEqual([[1125, 2250], [3000, 4000]])
  })
  it('skips a cue with no length, and times that are only words', () => {
    expect(parseCues('00:01.000 --> 00:01.000\nA\n\nNOTE\nold\n00:01.000 --> 00:02.000\nB')).toEqual([])
  })
  it.each([
    ['&nbsp;a&lrm;b&rlm;', '\u00a0a\u200eb\u200f'],
    ['{\\an8}Up', 'Up'],
    ['a {\\ b', 'a {\\ b'],
    ['<x <i><y <b>plain', 'plain'],
  ])('shows %j as %j', (written, text) => {
    expect(parseCues(`00:01.000 --> 00:02.000\n${written}`)[0]?.lines).toEqual([[{ text, italic: false, bold: false }]])
  })
  it('never treats markup as markup', () => {
    const cue = parseCues('WEBVTT\n\n00:01.000 --> 00:02.000\n<img src=x onerror=alert(1)>&lt;b&gt;x &what;')[0]
    expect(cue?.lines).toEqual([[{ text: '<b>x &what;', italic: false, bold: false }]])
  })
  it('finds what is on screen, with overlaps and exact ends', () => {
    const cue = (startMs: number, endMs: number) => ({ startMs, endMs, lines: [] })
    const cues = [cue(0, 10_000), cue(1000, 2000), cue(2000, 3000)]
    const starts = (ms: number) => cuesAt(cues, ms).map((one) => one.startMs)
    expect(starts(1500)).toEqual([0, 1000])
    expect(starts(2000)).toEqual([0, 2000])
    expect(starts(10_000)).toEqual([])
    expect(cuesAt([], 5)).toEqual([])
  })
})
