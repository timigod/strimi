import { describe, expect, it } from 'vitest'
import { episodeToPlay, seasonToOpen, swipe, turn } from '../src/choosing.ts'

const season = (seasonNumber: number, availableCount: number, watchedCount: number) => ({ seasonNumber, availableCount, watchedCount, episodeCount: availableCount })

describe('the season to open', () => {
  it('has something left to see', () => {
    expect(seasonToOpen([season(0, 3, 0), season(1, 8, 8), season(2, 2, 1), season(3, 4, 0)])?.seasonNumber).toBe(2)
  })
  it('stays on the partially available first season', () => {
    const partial = { ...season(1, 2, 2), episodeCount: 12 }
    expect(seasonToOpen([partial, season(2, 2, 0)])).toBe(partial)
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
  const first = { episodeNumber: 1, played: true }
  const second = { episodeNumber: 2, played: true }
  const third = { episodeNumber: 3, played: false }
  const later = [{ episodeNumber: 4, played: false, positionMs: 8000 }, { episodeNumber: 12, played: false }]
  it('resumes the next episode, or replays from the beginning', () => {
    expect(episodeToPlay([first, second, third, ...later])).toBe(third)
    expect(episodeToPlay([first, second])).toBe(first)
    expect(episodeToPlay([])).toBeUndefined()
  })
  it('requires every earlier number, even before a resume', () => {
    expect(episodeToPlay([first, second, ...later])).toBeUndefined()
    expect(episodeToPlay(later)).toBeUndefined()
    expect(episodeToPlay([{ ...first, episodeNumber: null }])).toBeUndefined()
    expect(episodeToPlay([{ ...first, episodeNumberEnd: 2 }, third])).toBe(third)
    expect(episodeToPlay([{ ...first, episodeNumberEnd: 0 }, second, third])).toBe(third)
    expect(episodeToPlay([{ ...first, episodeNumberEnd: 2 }, ...later])).toBeUndefined()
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
