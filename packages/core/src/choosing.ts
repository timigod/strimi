/** What to open first: a season, an episode, a slide. */

export interface SeasonCount {
  seasonNumber: number
  availableCount: number
  watchedCount: number
}

/** Where somebody goes on: the first season with something they have not seen. */
export function seasonToOpen<T extends SeasonCount>(seasons: readonly T[]): T | undefined {
  // Specials belong to no season, so they are never where a show starts.
  const numbered = seasons.filter((season) => season.seasonNumber > 0)
  return numbered.find((season) => season.availableCount > season.watchedCount)
    ?? numbered.findLast((season) => season.availableCount > 0)
    ?? seasons[0]
}

export interface EpisodePlace {
  positionMs: number
  played: boolean
}

/** The one somebody is part way through, else the first they have not seen. */
export const episodeToPlay = <T extends EpisodePlace>(episodes: readonly T[]): T | undefined =>
  episodes.find((episode) => episode.positionMs > 0 && !episode.played) ?? episodes.find((episode) => !episode.played) ?? episodes[0]

/** The slide after or before this one, going round. */
export const turn = (at: number, by: number, count: number): number => (count === 0 ? 0 : (((at + by) % count) + count) % count)

/** Which way a finger went. Up and down is scrolling, and a little is a tap. */
export function swipe(byX: number, byY: number): -1 | 0 | 1 {
  if (Math.abs(byX) < 44 || Math.abs(byX) < Math.abs(byY) * 1.4) return 0
  return -Math.sign(byX) as -1 | 1
}
