import { describe, expect, it } from 'vitest'
import { ABR, BITRATES, pictureTier, START_TIME_TICKS, startAbr, startBitrate, stepAbr } from '../src/abr.ts'
import type { AbrEvent, AbrState, Engine, Quality } from '../src/abr.ts'

type Timed = [seconds: number, event: AbrEvent]

function run(events: Timed[], options: { engine?: Engine; quality?: Quality; device?: 'mobile' | 'desktop' } = {}) {
  let state: AbrState = startAbr({
    engine: options.engine ?? 'mse',
    device: options.device ?? 'desktop',
    quality: options.quality ?? 'auto',
    now: 0,
  })
  const changes: [number, number, string][] = []
  for (const [at, event] of events) {
    const step = stepAbr(state, event, at * 1000)
    state = step.state
    if (step.change) changes.push([at, step.change.bitrate, step.change.reason])
  }
  return { state, changes }
}

const slow = (bitsPerSecond: number, bufferAheadS = 1): AbrEvent => ({
  type: 'throughput',
  bitsPerSecond,
  bufferAheadS,
})
const stalled: AbrEvent = { type: 'stalled' }
const playing: AbrEvent = { type: 'playing' }
const tick: AbrEvent = { type: 'tick' }

describe('starting', () => {
  it('stays under the cap for the device', () => {
    expect(startBitrate('mobile')).toBe(4_000_000)
    expect(startBitrate('desktop')).toBe(10_000_000)
  })
  it('uses a measurement when there is one, and never goes below the lowest', () => {
    expect(startBitrate('desktop', 6_900_000)).toBe(6_000_000)
    expect(startBitrate('desktop', 6_800_000)).toBe(4_000_000)
    expect(startBitrate('mobile', 50_000_000)).toBe(4_000_000)
    expect(startBitrate('mobile', 1)).toBe(800_000)
  })
  it('always asks for the whole film', () => expect(START_TIME_TICKS).toBe(0))
  it('has nothing to remember yet', () => {
    expect(run([]).state).toMatchObject({ stalls: [], switches: [], slowInARow: 0, lastThroughput: undefined })
  })
  it('has qualities in falling order', () => {
    expect([...BITRATES].sort((a, b) => b - a)).toEqual([...BITRATES])
  })
})

describe('stepping down', () => {
  it('waits for two seconds of starvation', () => {
    expect(run([[20, stalled], [21.9, tick]]).changes).toEqual([])
    expect(run([[20, stalled], [22, tick]]).changes).toEqual([[22, 6_000_000, 'starved']])
  })
  it('acts on two stalls that add up to 5% of 30 seconds', () => {
    const two = (length: number): Timed[] => [
      [20, stalled], [20 + length, playing], [30, stalled], [30 + length, playing],
    ]
    expect(run(two(0.74)).changes).toEqual([])
    expect(run(two(0.75)).changes).toEqual([[30.75, 6_000_000, 'stalling']])
  })
  it('does not act on one stall, or on a second one after the window', () => {
    expect(run([[20, stalled], [21.6, playing], [22, tick]]).changes).toEqual([])
    expect(run([[20, stalled], [21, playing], [52, stalled], [53, playing]]).changes).toEqual([])
  })
  it('acts on three slow samples in a row with a short buffer', () => {
    expect(run([[20, slow(11e6)], [22, slow(11e6)]]).changes).toEqual([])
    expect(run([[20, slow(11e6)], [22, slow(12e6)], [24, slow(11e6)], [26, slow(11e6)]]).changes).toEqual([])
    expect(run([[20, slow(11e6)], [22, slow(11e6)], [24, slow(11e6)]]).changes).toEqual([[24, 6_000_000, 'slow']])
    expect(run([[20, slow(11e6, 4)], [22, slow(11e6, 4)], [24, slow(11e6, 4)]]).changes).toEqual([])
  })
  it('goes straight to what the network can carry', () => {
    const at = (rate: number) => run([[20, slow(rate)], [22, slow(rate)], [24, slow(rate)]]).changes[0]?.[1]
    expect(at(6_000_000 * ABR.headroom)).toBe(6_000_000)
    expect(at(6_500_000)).toBe(4_000_000)
    expect(at(3e6)).toBe(2_500_000)
    expect(at(1e5)).toBe(800_000)
  })
  it('goes down one at a time when it is stalls that say so', () => {
    expect(run([[20, slow(3e6, 30)], [21, stalled], [23, tick]]).changes).toEqual([[23, 6_000_000, 'starved']])
  })
  it('counts neither a rate with exactly enough room nor a stall that ends as the window starts', () => {
    expect(run([[20, slow(11.5e6)], [22, slow(11.5e6)], [24, slow(11.5e6)]]).changes).toEqual([])
    expect(run([[20, stalled], [21, playing], [49.3, stalled], [51, playing]]).changes).toEqual([])
  })
  it('has nowhere to go from the lowest', () => {
    const { changes } = run([[20, slow(1e5)], [22, slow(1e5)], [24, slow(1e5)], [40, stalled], [50, tick]])
    expect(changes).toHaveLength(1)
  })
  it('counts one long stall once, however often it is reported', () => {
    expect(run([[20, stalled], [21, stalled], [21.8, stalled], [22, tick]]).changes.map(([at]) => at)).toEqual([22])
  })
  it('is not told twice that playback is fine', () => {
    const { state } = run([[20, playing], [21, { type: 'idle' }]])
    expect(state.calmSince).toBe(0)
  })
  it('does not count waiting while paused or seeking', () => {
    expect(run([[20, stalled], [21, { type: 'idle' }], [30, tick]]).changes).toEqual([])
  })
})

describe('restraint', () => {
  it('leaves the start and each change alone for twelve seconds', () => {
    expect(run([[1, stalled], [11.9, tick]]).changes).toEqual([])
    const { changes } = run([[20, stalled], [22, tick], [23, stalled], [33.9, tick], [34, tick]])
    expect(changes.map(([at]) => at)).toEqual([22, 34])
  })
  it('changes at most three times in two minutes', () => {
    const events: Timed[] = [[20, stalled]]
    for (let at = 21; at <= 160; at += 1) events.push([at, at % 13 === 0 ? stalled : tick])
    const { changes } = run(events)
    const times = changes.map(([at]) => at)
    for (const [index, at] of times.entries()) {
      const earlier = times[index - ABR.maxSwitches]
      if (earlier !== undefined) expect(at - earlier).toBeGreaterThanOrEqual(120)
    }
    expect(times.length).toBeGreaterThan(3)
  })
  it('may change again exactly two minutes after the first of three', () => {
    const { changes } = run([
      [20, stalled], [22, tick], [23, stalled], [34, tick], [35, stalled], [46, tick], [47, stalled], [141.9, tick], [142, tick],
    ])
    expect(changes.map(([at]) => at)).toEqual([22, 34, 46, 142])
  })
  it('leaves the best alone', () => {
    const { state, changes } = run([[20, stalled], [60, tick]], { quality: 'best' })
    expect(changes).toEqual([])
    expect(state.bitrate).toBeUndefined()
  })
})

describe('stepping up', () => {
  it('needs ninety calm seconds and room for the next quality', () => {
    const mobile = { device: 'mobile' } as const
    expect(run([[80, slow(20e6, 30)], [89.9, tick]], mobile).changes).toEqual([])
    expect(run([[80, slow(20e6, 30)], [90, tick]], mobile).changes).toEqual([[90, 6_000_000, 'recovered']])
    expect(run([[80, slow(6.8e6, 30)], [90, tick]], mobile).changes).toEqual([])
    expect(run([[80, slow(6_000_000 * ABR.headroom, 30)], [90, tick]], mobile).changes).toHaveLength(1)
    expect(run([[90, tick]], mobile).changes).toEqual([])
  })
  it('waits twice as long where throughput cannot be measured', () => {
    const native = { device: 'mobile', engine: 'native' } as const
    expect(run([[180, tick], [360, tick]], native).changes).toEqual([])
    const recovering: Timed[] = [[20, stalled], [22, tick], [201.9, tick], [202, tick]]
    expect(run(recovering, native).changes).toEqual([[22, 2_500_000, 'starved'], [202, 4_000_000, 'recovered']])
    expect(run(recovering, { engine: 'native' }).changes.at(-1)).toEqual([202, 10_000_000, 'recovered'])
  })
  it('starts counting again after any stall', () => {
    const events: Timed[] = [[50, stalled], [51, playing], [60, slow(20e6, 30)], [140, tick], [141, tick]]
    expect(run(events, { device: 'mobile' }).changes.map(([at]) => at)).toEqual([141])
  })
  it('ignores measurements for the original file', () => {
    const { state, changes } = run([[80, slow(1e5)], [300, tick]], { quality: 'best' })
    expect(changes).toEqual([])
    expect(state.slowInARow).toBe(0)
  })
  it('stops at the best', () => {
    expect(run([[80, slow(90e6, 30)], [300, tick]]).changes).toEqual([])
  })
})

describe('saving data', () => {
  const quality = 'save-data'
  it('starts low on every device', () => {
    for (const device of ['mobile', 'desktop'] as const) expect(run([], { quality, device }).state.bitrate).toBe(1_500_000)
  })
  it('still steps down when even that is too much, and back up, but never past its cap', () => {
    const { changes } = run([[20, stalled], [22, tick], [23, playing], [100, slow(90e6, 30)], [113, tick], [300, tick]], { quality })
    expect(changes).toEqual([[22, 800_000, 'starved'], [113, 1_500_000, 'recovered']])
  })
  it('stays under its cap where throughput cannot be measured too', () => {
    expect(run([[400, tick]], { quality, engine: 'native' }).changes).toEqual([])
  })
})

describe('the word for a picture', () => {
  it('is one of three', () => {
    expect(BITRATES.map(pictureTier)).toEqual(['high', 'high', 'medium', 'medium', 'low', 'low'])
  })
})
