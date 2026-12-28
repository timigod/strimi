import { describe, expect, it } from 'vitest'
import {
  GESTURE_IDLE, GESTURES, keepOrder, PERMANENT_ELEMENTS, SHELL, shellLayout, skipAt, stepGesture, TOASTS, trickplayFrame,
} from '../src/interaction-contract.ts'
import type { GestureAction, GestureEvent, GestureState } from '../src/interaction-contract.ts'

const WIDTH = 390

function gestures(events: [ms: number, event: GestureEvent][]): GestureAction[] {
  let state: GestureState = GESTURE_IDLE
  return events.flatMap(([now, event]) => {
    const step = stepGesture(state, event, now)
    state = step.state
    return step.actions
  })
}
const down = (x: number, y = 100): GestureEvent => ({ type: 'down', x, y, width: WIDTH })
const up: GestureEvent = { type: 'up', width: WIDTH }
const timer: GestureEvent = { type: 'timer' }
const toggle: GestureAction = { type: 'toggle-controls' }

describe('the shell', () => {
  it('locks what may not drift', () => {
    expect(SHELL).toMatchObject({ tabBarDetachmentPx: 0, horizontalOverflowPx: 0, edgeGutterPx: 20, smallestInputPx: 16 })
    expect(PERMANENT_ELEMENTS).toEqual(['video', 'canvas'])
    expect(TOASTS.popover).toBe('manual')
  })
  it('follows the keyboard and nothing else', () => {
    const at = (visibleHeight: number, scale = 1) => shellLayout({ innerHeight: 844, visibleHeight, scale })
    expect(at(844)).toEqual({ height: 844, keyboard: false })
    expect(at(800)).toEqual({ height: 844, keyboard: false })
    expect(at(724)).toEqual({ height: 724, keyboard: true })
    expect(at(422, 2)).toEqual({ height: 844, keyboard: false })
    expect(at(422, 1.01)).toEqual({ height: 422, keyboard: true })
  })
})

describe('gestures', () => {
  it('starts with nothing pressed', () => {
    expect(GESTURE_IDLE).toStrictEqual({ press: undefined, holding: false, lastTap: undefined })
  })
  it('toggles the controls on one tap, at once', () => {
    expect(gestures([[0, down(200)], [90, up]])).toEqual([toggle])
  })
  it.each([[60, -10_000], [330, 10_000]])('seeks on a double tap at %i', (x, byMs) => {
    expect(gestures([[0, down(x)], [50, up], [150, down(x)], [200, up]])).toEqual([toggle, toggle, { type: 'seek', byMs }])
  })
  it('still seeks when the second tap is exactly 280 ms later', () => {
    expect(gestures([[0, down(60)], [50, up], [300, down(60)], [330, up]])).toHaveLength(3)
  })
  it.each([130, 260])('counts %i as the middle', (x) => {
    expect(gestures([[0, down(x)], [50, up], [100, down(x)], [150, up]])).toEqual([toggle, toggle])
  })
  it('does not seek for slow taps, different sides or the middle', () => {
    for (const events of [
      [[0, down(60)], [50, up], [300, down(60)], [331, up]],
      [[0, down(60)], [50, up], [100, down(330)], [150, up]],
      [[0, down(200)], [50, up], [100, down(200)], [150, up]],
    ] as [number, GestureEvent][][]) {
      expect(gestures(events)).toEqual([toggle, toggle])
    }
  })
  it('doubles the speed after 380 ms and puts it back on release', () => {
    expect(GESTURES.holdMs).toBe(380)
    expect(gestures([[0, down(200)], [379, timer], [379, up]])).toEqual([toggle])
    expect(gestures([[100, down(200)], [400, timer], [410, up]])).toEqual([toggle])
    const hold: GestureAction[] = [{ type: 'hold-start', rate: 2 }, { type: 'hold-end' }]
    expect(gestures([[0, down(200)], [380, timer], [381, timer], [900, up]])).toEqual(hold)
    expect(gestures([[0, down(200)], [380, timer], [900, { type: 'cancel' }]])).toEqual(hold)
  })
  it('keeps holding while the finger drifts, but a drag before that is not a press', () => {
    const drift: GestureEvent = { type: 'move', x: 260, y: 100 }
    expect(gestures([[0, down(200)], [380, timer], [500, drift], [900, up]])).toHaveLength(2)
    expect(gestures([[0, down(200)], [100, drift], [380, timer], [400, up]])).toEqual([])
    expect(gestures([[0, down(200)], [100, { type: 'move', x: 206, y: 108 }], [150, up]])).toEqual([toggle])
  })
  it('ignores the edges, where the phone has its own gestures', () => {
    for (const x of [0, 19, WIDTH - 19, WIDTH]) expect(gestures([[0, down(x)], [380, timer], [400, up]])).toEqual([])
    for (const x of [20, WIDTH - 20]) expect(gestures([[0, down(x)], [50, up]])).toEqual([toggle])
  })
  it('forgets a press the browser took away', () => {
    expect(gestures([[0, down(200)], [50, { type: 'cancel' }], [60, up]])).toEqual([])
  })
  it('ignores a second finger, a stray release and a stray cancel', () => {
    expect(gestures([[0, down(200)], [10, down(60)], [50, up]])).toEqual([toggle])
    expect(gestures([[0, up], [1, { type: 'cancel' }], [2, timer], [3, { type: 'move', x: 1, y: 1 }]])).toEqual([])
  })
})

describe('previews and markers', () => {
  const sheet = { width: 160, height: 90, columns: 4, rows: 3, count: 14, intervalMs: 2000, urls: ['a', 'b'] }
  it('finds a picture on the right sheet', () => {
    expect(trickplayFrame(sheet, 0)).toEqual({ url: 'a', x: 0, y: 0 })
    expect(trickplayFrame(sheet, 11_999)).toEqual({ url: 'a', x: 160, y: 90 })
    expect(trickplayFrame(sheet, 24_000)).toEqual({ url: 'b', x: 0, y: 0 })
    expect(trickplayFrame(sheet, 999_999)).toEqual({ url: 'b', x: 160, y: 0 })
    expect(trickplayFrame(sheet, -5)).toEqual({ url: 'a', x: 0, y: 0 })
    expect(trickplayFrame({ ...sheet, urls: [] }, 0)).toBeUndefined()
  })
  it('offers to skip only while it saves something', () => {
    const markers = [{ kind: 'commercial', startMs: 0, endMs: 9000 }, { kind: 'intro', startMs: 2000, endMs: 7000 }]
    expect(skipAt(markers, 1999)).toBeUndefined()
    expect(skipAt(markers, 2000)).toEqual({ label: 'Skip intro', toMs: 7000 })
    expect(skipAt(markers, 6000)).toBeUndefined()
    expect(skipAt([], 0)).toBeUndefined()
    const label = (kind: string) => skipAt([{ kind, startMs: 0, endMs: 9000 }], 0)?.label
    expect(['recap', 'outro', 'toString'].map(label)).toEqual(['Skip recap', 'Skip credits', undefined])
  })
})

describe('live rows', () => {
  const rows = (keys: string) => [...keys].map((key) => ({ key }))
  it.each([['abc', 'cab', 'abc'], ['abc', 'dbca', 'dabc'], ['abc', 'c', 'c'], ['', 'ba', 'ba'], ['ab', '', '']])(
    'shows %s, hears %s, shows %s',
    (shown, next, expected) => expect(keepOrder(rows(shown), rows(next))).toEqual(rows(expected)),
  )
})
