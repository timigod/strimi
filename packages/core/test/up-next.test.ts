import { describe, expect, it } from 'vitest'
import { activeSkipMarker, ARMED, matchTrackCarryover, stepUpNext, terminalOutro } from '../src/up-next.ts'
import type { UpNextInput, UpNextState } from '../src/up-next.ts'
import type { SubtitleTrack } from '../src/subtitles.ts'

const outro = { kind: 'outro', startMs: 50_000, endMs: 90_000 }
describe('credit markers', () => {
  it('requires ordered bounds, the second half and the last tenth', () => {
    const valid = (startMs: number, endMs: number, kind = 'outro') =>
      terminalOutro([{ kind, startMs, endMs }], 100_000) !== undefined
    expect(valid(50_000, 90_000)).toBe(true)
    expect(valid(49_999, 100_000)).toBe(false)
    expect(valid(50_000, 89_999)).toBe(false)
    expect(valid(50_000, 100_000)).toBe(true)
    expect(valid(50_000, 100_001)).toBe(false)
    expect(valid(90_000, 90_000)).toBe(false)
    expect(valid(95_000, 90_000)).toBe(false)
    expect(valid(50_000, 90_000, 'intro')).toBe(false)
    const last = { ...outro, startMs: 95_000, endMs: 100_000 }
    expect(terminalOutro([outro, last], 100_000)).toBe(last)
  })
  it('protects even exactly fifteen seconds of story', () => {
    const credits = { ...outro, startMs: 200_000, endMs: 285_000 }
    expect(terminalOutro([credits], 300_000)).toBeUndefined()
    expect(terminalOutro([credits], 299_999)).toBe(credits)
    expect(activeSkipMarker([credits], 201_000, 300_000, true)).toEqual({ label: 'Skip credits', toMs: 285_000 })
    expect(activeSkipMarker([outro], 50_000, 100_000, true)).toBeUndefined()
    expect(activeSkipMarker([outro], 50_000, 100_000, false)?.toMs).toBe(90_000)
  })
})

const input: UpNextInput = {
  offer: 'next', positionMs: 50_000, durationMs: 100_000, outro, ended: false,
  autoPlayNext: true, handsFree: 0, nativeFullscreen: false, documentHidden: false,
  paused: false, elapsedMs: 1000, dismiss: false, warmed: false,
}
const step = (part: Partial<UpNextInput> = {}, state: UpNextState = ARMED) => stepUpNext(state, { ...input, ...part })
const hidden = { state: { phase: 'hidden' }, action: 'none' }
const counting = { phase: 'counting', remainingMs: 8000, totalMs: 8000 } as const

describe('the offer for one episode', () => {
  it('prepares only the still once, fifteen seconds before the offer', () => {
    expect(step({ positionMs: 34_999 })).toEqual(hidden)
    expect(step({ positionMs: 35_000 })).toEqual({ state: ARMED, action: 'prewarm-image' })
    expect(step({ positionMs: 49_999, warmed: true }, counting)).toEqual(hidden)
    expect(step({ outro: undefined, positionMs: 84_999 })).toEqual(hidden)
    expect(step({ outro: undefined, positionMs: 85_000 }).action).toBe('prewarm-image')
    expect(step({ outro: undefined, positionMs: 100_000, warmed: true })).toEqual(hidden)
  })
  it('uses eight uninterrupted seconds, including across the end frame', () => {
    expect(step()).toEqual({ state: counting, action: 'none' })
    const left = step({ elapsedMs: 7999 }, counting).state
    expect(left.remainingMs).toBe(1)
    const held = step({ paused: true }, left).state
    expect(held).toEqual({ ...left, phase: 'paused-countdown' })
    const resumed = step({ ended: true }, held).state
    expect(resumed).toEqual(left)
    expect(step({ elapsedMs: 1 }, resumed)).toEqual({ state: ARMED, action: 'advance' })
    expect(step({ elapsedMs: 2 }, resumed).action).toBe('advance')
  })
  it('waits for the end without a marker, then counts six seconds', () => {
    const end = { ended: true, outro: undefined }
    const start = step(end).state
    expect(start).toEqual({ phase: 'counting', totalMs: 6000, remainingMs: 6000 })
    expect(step({ ...end, elapsedMs: 6000 }, start).action).toBe('advance')
    expect(step({ autoPlayNext: false }).state.phase).toBe('manual-ready')
    expect(step({ ...end, autoPlayNext: false }).state.phase).toBe('manual-ready')
  })
  it('keeps a dismissal until a rewind before credits', () => {
    const dismissed = step({ dismiss: true }, counting).state
    expect(dismissed).toEqual({ phase: 'dismissed' })
    expect(step({ ended: true }, dismissed)).toEqual({ state: dismissed, action: 'none' })
    expect(step({ positionMs: 0 }, dismissed)).toEqual(hidden)
  })
  it('defers an invisible invitation until the end', () => {
    for (const mode of [{ nativeFullscreen: true }, { documentHidden: true }]) {
      expect(step(mode, counting)).toEqual(hidden)
      expect(step({ ...mode, ended: true }).state.remainingMs).toBe(6000)
    }
  })
  it('stops at the fourth episode, and never counts down gaps or finales', () => {
    expect(step({ handsFree: 2 }).state).toEqual(counting)
    expect(step({ handsFree: 3 })).toEqual(hidden)
    expect(step({ handsFree: 3, ended: true }).state.phase).toBe('binge-guard')
    expect(step({ handsFree: 4, ended: true }).state.phase).toBe('binge-guard')
    for (const offer of ['gap', 'finale'] as const) {
      expect(step({ offer })).toEqual(hidden)
      expect(step({ offer, ended: true })).toEqual({ state: { phase: offer }, action: 'none' })
    }
    expect(step({ offer: undefined, ended: true })).toEqual(hidden)
  })
})

describe('carried tracks', () => {
  const audio = { index: 4, label: 'Main', language: 'eng' }
  const subtitle: SubtitleTrack = { ...audio, kind: 'styled', isDefault: false, url: null, captionsUrl: null }
  const previous = { audio, subtitle, plain: true }
  const other = { ...subtitle, language: 'fra' }
  const text = { ...subtitle, kind: 'text' } as const
  const signs = { ...subtitle, label: 'Signs' }
  it('remaps indexes by language, edition and kind', () => {
    const selected = { ...audio, index: 12 }
    const translated = { ...subtitle, index: 9 }
    expect(matchTrackCarryover(previous, {
      audio: [other, { ...audio, label: 'Commentary' }, selected],
      subtitles: [other, text, signs, translated],
    })).toEqual({ audio: selected, subtitle: translated, plain: true })
    expect(matchTrackCarryover(previous, { audio: [], subtitles: [text, signs] }).subtitle).toBe(signs)
    expect(matchTrackCarryover(previous, { audio: [], subtitles: [text] }).subtitle).toBe(text)
  })
  it('preserves Off and never guesses an unknown language', () => {
    const off = { audio: undefined, subtitle: undefined, plain: false }
    expect(matchTrackCarryover(off, { audio: [audio], subtitles: [subtitle] })).toEqual(off)
    const unknown = { ...audio, language: null }
    expect(matchTrackCarryover({ ...previous, audio: unknown }, {
      audio: [{ ...unknown, label: 'Other' }], subtitles: [other],
    })).toEqual({ ...off, plain: true })
  })
})
