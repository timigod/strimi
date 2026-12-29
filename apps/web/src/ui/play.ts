import { episodeToPlay, seasonToOpen } from '@strimi/core/choosing'
import { call } from '../api.ts'
import { watch } from '../router.ts'
import { attempt } from './data.ts'
import type { Card, Episode, Season } from './shapes.ts'
import { toast } from './toasts.tsx'

/** Where somebody goes on in a show that is in the library. */
export async function nextEpisode(seriesId: string): Promise<Episode | undefined> {
  const base = `/library/shows/${seriesId}/seasons`
  const { seasons } = await call<{ seasons: (Season & { watchedCount: number })[] }>('GET', base)
  const season = seasonToOpen(seasons.map((one) => ({ ...one, availableCount: one.availableCount ?? 0 })))
  if (!season) return undefined
  return episodeToPlay((await call<{ episodes: Episode[] }>('GET', `${base}/${season.seasonNumber}`)).episodes)
}

/** Plays a film, or the right episode of a show. Call it inside a tap. */
export async function play(card: Pick<Card, 'itemId' | 'mediaType' | 'title'>): Promise<void> {
  if (!card.itemId) return
  if (card.mediaType !== 'tv') return watch(card.itemId, card.title)
  // Which episode is asked for first. Safari lets the video start after that
  // only when it was touched during the tap itself.
  document.querySelector('video')?.load()
  const seriesId = card.itemId
  const answer = await attempt(async () => ({ episode: await nextEpisode(seriesId) }))
  if (answer?.episode) watch(answer.episode.itemId, card.title)
  else if (answer) toast('No episode is ready yet.')
}
