/** What the server tells the pages. Every address in here is on this site. */
import type { Marker, SubtitleTrack, Trickplay } from '@strimi/core'
import type { Phase } from '@strimi/core/wording'

export interface LeaseRef {
  leaseId: string
  generation: number
}

interface Coordinate {
  seasonNumber: number
  episodeNumber: number
}

interface Series {
  seriesId?: string | null
  tmdbId?: number | null
}

export interface NextEpisode extends Coordinate, Series {
  itemId: string
  title: string
  seriesTitle?: string
  durationMs?: number
  stillUrl?: string | null
}

export interface NextEpisodeGap extends Coordinate, Series {
  title?: string | null
  phase: 'acquiring' | 'missing' | 'upcoming'
  airDate?: string | null
  canRetry?: boolean
}

export interface NextAnswer {
  itemId: string | null
  nextGap?: NextEpisodeGap | null
}

export interface Finale {
  kind: 'season' | 'series'
  completedSeason: number
  tmdbId?: number | null
  nextSeason?: {
    seasonNumber: number
    phase: 'acquiring' | 'requestable' | 'upcoming'
    airDate?: string | null
  } | null
}

export interface Lease extends LeaseRef {
  mediaType?: Kind
  tmdbId?: number | null
  seasonNumber?: number
  episodeNumber?: number
  nextEpisode?: NextEpisode | null
  nextEpisodeGap?: NextEpisodeGap | null
  finale?: Finale | null
  itemId: string
  title: string
  durationMs: number
  /** Where this person left off, in any app. */
  resumeMs: number
  maxBitrate: number | null
  burnInIndex: number | null
  masterUrl: string
  audio: { index: number; label: string; language: string | null; selected: boolean }[]
  subtitles: SubtitleTrack[]
  fonts: { name: string; url: string }[]
  trickplay: Trickplay | null
  segments: Marker[]
}

export type Kind = 'movie' | 'tv'

export interface Rating {
  score: number | null
  tier: 'great' | 'good' | 'low' | null
  metacritic: number | null
  rottenTomatoes: number | null
}

/** A title in a list, from the library or from the catalog. */
export interface Card {
  aliases?: string[]
  itemId?: string | null
  mediaType: Kind | null
  tmdbId: number | null
  title: string
  year?: string | number | null
  posterUrl?: string | null
  overview?: string | null
  ratings?: Rating | null
  /** Only ever there for the owner. */
  addedBy?: string
  inLibrary?: boolean
  requestStatus?: Phase | null
  readyEpisodes?: number | null
  totalEpisodes?: number | null
  partial?: boolean
  played?: boolean
}

export interface HeroCard extends Card {
  backdropUrl: string
  addedByYou: boolean
}

/** Something to go on with, or the episode after it. */
export interface Going {
  playable?: boolean
  gap?: Pick<NextEpisodeGap, 'seasonNumber' | 'episodeNumber' | 'phase'> | null
  itemId?: string
  tmdbId: number | null
  seriesId: string | null
  mediaType: Kind
  title: string
  label: string | null
  episodeName?: string | null
  imageUrl: string | null
  durationMs?: number
  resumeMs?: number
  progress?: number
}

export interface LibraryAnswer {
  items: Card[]
  ratingsUnavailable: boolean
}

export interface HomeAnswer {
  ratingsUnavailable: boolean
  hero: HeroCard[]
  continueWatching: (Going & { itemId: string; durationMs: number })[]
  recentlyAdded: Card[]
  nextUp: Going[]
}

export interface Season {
  seasonNumber: number
  name: string
  episodeCount: number
  refilling?: boolean
  availableCount?: number | null
  watchedCount?: number
  airDate?: string | null
  released?: boolean
  status?: 'available' | 'partial' | 'requested' | 'none'
}

export interface Episode {
  itemId: string
  episodeNumber: number | null
  episodeNumberEnd?: number | null
  name: string | null
  overview: string | null
  durationMs: number
  positionMs: number
  played: boolean
  stillUrl: string | null
}

export interface SeasonAnswer {
  episodes: Episode[]
  missingEpisodes?: (Pick<NextEpisodeGap, 'episodeNumber' | 'phase' | 'airDate'> & { name?: string | null })[]
}

export interface TitleRequest {
  phase: Phase | null
  progress: number | null
  done: number
  total: number
  canRetry: boolean
  canCancel: boolean
  canWithdraw?: boolean
  canRequest: boolean
  canJoin?: boolean
  notOutYet: boolean
  wished: boolean
  message: string | null
  secondsLeft?: number | null
}

/** Everything on a title's own page. */
export interface Hub {
  ratingsUnavailable: boolean
  mediaType: Kind
  tmdbId: number
  title: string
  year: string | null
  released: string | null
  runtime: number | null
  genres: string[]
  overview: string | null
  tagline: string | null
  backdropUrl: string | null
  posterUrl: string | null
  trailerKey: string | null
  cast: { name: string; character: string | null; photoUrl: string | null }[]
  ratings: Rating | null
  addedBy?: string
  library: {
    available: boolean
    itemId: string | null
    playableItemId: string | null
    nextGap?: NextEpisodeGap | null
    partial?: boolean
    readyEpisodes: number | null
    totalEpisodes: number | null
    seasons: Season[]
  }
  request: TitleRequest
  diarySummary: { entryId: string; count: number; lastWatched: string; rating: number | null; liked: boolean } | null
}

export interface Tracked {
  mediaType: Kind
  tmdbId: number
  title: string
  posterUrl: string | null
  itemId: string | null
  phase: Phase
  progress: number | null
  secondsLeft?: number | null
  /** Whether more of it is still to come. */
  more: boolean
  done: number
  total: number
  message: string | null
  released: string | null
  mine: boolean
  canRetry: boolean
  canCancel: boolean
  canWithdraw?: boolean
  addedBy?: string
}

export interface Tracker {
  items: Tracked[]
  unwatchedCount: number
  unwatchedLimit: number | null
}

export interface Entry {
  id: string
  tmdbId: number
  title: string
  year: string | null
  poster: string | null
  itemId: string | null
  deviceName: string | null
  watchedDate: string
  rating: number | null
  liked: boolean
  rewatch: boolean
  reviewText: string | null
  containsSpoilers: boolean
  publishReview: boolean
  automatic: boolean
  remoteStatus: string | null
  remoteError: string | null
}

export interface Diary {
  entries: Entry[]
  pendingPrompt: Entry | null
  /** Taken out here, while the copy in the other diary would not go. */
  leftBehind: Entry[]
}
