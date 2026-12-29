import { episodeToPlay, seasonToOpen } from '@strimi/core/choosing'
import { call } from '../api.ts'
import { watch } from '../router.ts'
import { attempt } from './data.ts'
import type { Card, Episode, NextAnswer, Season } from './shapes.ts'
import { toast } from './toasts.tsx'

/** Where somebody goes on in a show that is in the library. */
export async function nextEpisode(seriesId: string): Promise<Pick<Episode, 'itemId'> | undefined> {
  const next = await call<NextAnswer>('GET', `/library/shows/${seriesId}/next`)
  if (next.nextGap || !next.itemId) return undefined
  if ('nextGap' in next) return { itemId: next.itemId }
  // Older servers only sent an ID. Verify their choice against the episode list.
  const base = `/library/shows/${seriesId}/seasons`
  const { seasons } = await call<{ seasons: (Season & { watchedCount: number })[] }>('GET', base)
  const season = seasonToOpen(seasons.map((one) => ({ ...one, availableCount: one.availableCount ?? 0 })))
  if (!season || !season.availableCount || !season.seasonNumber) return undefined
  const { episodes } = await call<{ episodes: Episode[] }>('GET', `${base}/${season.seasonNumber}`)
  const candidate = episodeToPlay(episodes)
  if (candidate?.played && season.watchedCount < season.episodeCount) return undefined
  return candidate
}

/** Plays a film, or the right episode of a show. Call it inside a tap. */
export async function play(card: Pick<Card, 'itemId' | 'mediaType' | 'title' | 'tmdbId'>): Promise<void> {
  if (!card.itemId) return
  const context = card.tmdbId && card.mediaType ? { mediaType: card.mediaType, tmdbId: card.tmdbId } : undefined
  if (card.mediaType !== 'tv') return watch(card.itemId, card.title, context)
  // Which episode is asked for first. Safari lets the video start after that
  // only when it was touched during the tap itself.
  document.querySelector('video')?.load()
  const seriesId = card.itemId
  const answer = await attempt(async () => ({ episode: await nextEpisode(seriesId) }))
  if (answer?.episode) watch(answer.episode.itemId, card.title, context)
  else if (answer) toast('No episode is ready yet.')
}
