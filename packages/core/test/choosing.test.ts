import { describe, expect, it } from 'vitest'
import { episodeToPlay, seasonToOpen, swipe, turn } from '../src/choosing.ts'

const season = (seasonNumber: number, availableCount: number, watchedCount: number) => ({ seasonNumber, availableCount, watchedCount })

describe('the season to open', () => {
  it('has something left to see', () => {
    expect(seasonToOpen([season(0, 3, 0), season(1, 8, 8), season(2, 2, 1), season(3, 4, 0)])?.seasonNumber).toBe(2)
  })
  it('is the last one here when all are seen', () => {
    expect(seasonToOpen([season(1, 8, 8), season(2, 1, 1), season(3, 0, 0)])?.seasonNumber).toBe(2)
  })
  it('is the first when none is here', () => {
    expect(seasonToOpen([season(1, 0, 0), season(2, 0, 0)])?.seasonNumber).toBe(1)
    expect(seasonToOpen([season(0, 3, 1)])?.seasonNumber).toBe(0)
    expect(seasonToOpen([])).toBeUndefined()
  })
})

describe('the episode to play', () => {
  const [seen, begun, fresh, again] = [{ positionMs: 0, played: true }, { positionMs: 5, played: false }, { positionMs: 0, played: false }, { positionMs: 5, played: true }]
  it('is the one begun, then the next, then the first', () => {
    expect(episodeToPlay([again, fresh, begun])).toBe(begun)
    expect(episodeToPlay([seen, again, fresh, { ...fresh }])).toBe(fresh)
    expect(episodeToPlay([seen, again])).toBe(seen)
    expect(episodeToPlay([])).toBeUndefined()
  })
})

describe('slides', () => {
  it('go round', () => {
    expect(turn(0, 1, 3)).toBe(1)
    expect(turn(2, 1, 3)).toBe(0)
    expect(turn(0, -1, 3)).toBe(2)
    expect(turn(0, 1, 0)).toBe(0)
  })
  it('follow a finger that goes sideways', () => {
    expect(swipe(-44, 0)).toBe(1)
    expect(swipe(44, 0)).toBe(-1)
    expect(swipe(43, 0)).toBe(0)
    expect(swipe(-43, 0)).toBe(0)
    expect(swipe(70, 50)).toBe(-1)
    expect(swipe(-70, -50)).toBe(1)
    expect(swipe(70, 51)).toBe(0)
    expect(swipe(70, -51)).toBe(0)
  })
})
