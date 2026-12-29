import { skipAt } from './interaction-contract.ts'
import type { Marker } from './interaction-contract.ts'
import type { SubtitleTrack } from './subtitles.ts'

export const OUTRO_TAIL_SLACK_MS = 15_000
export const OUTRO_COUNTDOWN_MS = 8_000
export const ENDED_COUNTDOWN_MS = 6_000
export const PREWARM_IMAGE_LEAD_MS = 15_000
export const MAX_HANDS_FREE_ADVANCES = 3

/** A full fifteen seconds after the marker belongs to the story. */
export function terminalOutro(markers: readonly Marker[], durationMs: number): Marker | undefined {
  return markers.findLast(({ kind, startMs, endMs }) => kind === 'outro'
    && startMs >= durationMs * 0.5 && startMs < endMs && endMs <= durationMs
    && endMs >= durationMs * 0.9 && durationMs - endMs < OUTRO_TAIL_SLACK_MS)
}

export function activeSkipMarker(markers: readonly Marker[], positionMs: number, durationMs: number, hasNextEpisode: boolean) {
  return skipAt(markers, positionMs, hasNextEpisode ? terminalOutro(markers, durationMs) : undefined)
}

type Phase = 'hidden' | 'counting' | 'paused-countdown' | 'manual-ready' | 'dismissed' | 'binge-guard' | 'gap' | 'finale'
export interface UpNextState {
  phase: Phase
  remainingMs?: number
  totalMs?: number
}
export const ARMED: UpNextState = { phase: 'hidden' }

export interface UpNextInput {
  offer: 'next' | 'gap' | 'finale' | undefined
  positionMs: number
  durationMs: number
  outro: Marker | undefined
  ended: boolean
  autoPlayNext: boolean
  handsFree: number
  nativeFullscreen: boolean
  documentHidden: boolean
  /** Transport, menus, dragging and focus can all hold the same timer. */
  paused: boolean
  elapsedMs: number
  dismiss: boolean
  warmed: boolean
}

interface Step {
  state: UpNextState
  action: 'none' | 'prewarm-image' | 'advance'
}

const show = (phase: Phase): Step => ({ state: { phase }, action: 'none' })

/** Elapsed time is supplied by the player. Never charge time before an offer or across a pause. */
export function stepUpNext(state: UpNextState, input: UpNextInput): Step {
  const { offer, ended, outro, positionMs, durationMs, paused } = input
  if (offer !== 'next') return show(ended && offer ? offer : 'hidden')

  const trigger = outro?.startMs ?? durationMs
  if (!ended && (!outro || positionMs < trigger)) {
    const warm = !input.warmed && positionMs >= trigger - PREWARM_IMAGE_LEAD_MS
    return { state: ARMED, action: warm ? 'prewarm-image' : 'none' }
  }
  if (input.dismiss || state.phase === 'dismissed') return show('dismissed')
  if (input.handsFree >= MAX_HANDS_FREE_ADVANCES) return show(ended ? 'binge-guard' : 'hidden')
  if (!ended && (input.nativeFullscreen || input.documentHidden)) return show('hidden')
  if (!input.autoPlayNext) return show('manual-ready')

  const totalMs = state.totalMs ?? (ended ? ENDED_COUNTDOWN_MS : OUTRO_COUNTDOWN_MS)
  const elapsed = !paused && state.phase === 'counting' ? input.elapsedMs : 0
  const remainingMs = (state.remainingMs ?? totalMs) - elapsed
  if (remainingMs <= 0) return { state: ARMED, action: 'advance' }
  return { state: { phase: paused ? 'paused-countdown' : 'counting', totalMs, remainingMs }, action: 'none' }
}

type Track = Pick<SubtitleTrack, 'label' | 'language'> & { kind?: string }
export interface TrackChoice {
  audio: Track | undefined
  subtitle: SubtitleTrack | undefined
  plain: boolean
}

/** Stream indexes belong to one file. Prefer the same edition, then the same language. */
function match<T extends Track>(tracks: readonly T[], wanted: Track | undefined): T | undefined {
  if (!wanted) return undefined
  const same = tracks.filter((track) => track.language === wanted.language)
  return same.find((track) => track.label === wanted.label && track.kind === wanted.kind)
    ?? (wanted.language ? same.find((track) => track.kind === wanted.kind) ?? same[0] : undefined)
}

export function matchTrackCarryover<T extends Track>(previous: TrackChoice, next: { audio: T[]; subtitles: SubtitleTrack[] }) {
  return {
    audio: match(next.audio, previous.audio),
    subtitle: match(next.subtitles, previous.subtitle),
    plain: previous.plain,
  }
}
