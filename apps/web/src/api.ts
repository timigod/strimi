import type { Marker, Preferences, SubtitleTrack, Trickplay } from '@strimi/core'

/** What the server can do. Controls appear only for what is here. */
export interface Capabilities {
  version: 1
  mode: 'demo' | 'solo' | 'friends'
  ratings: { available: boolean; provider: string | null }
  reviews: { available: boolean; sources: string[] }
  diary: { available: boolean; providers: string[] }
  catalog: { available: boolean }
  requests: { available: boolean; unwatchedLimit: number }
  connect: { available: boolean; tvHost: string | null }
  streaming: { available: boolean; burnIn: boolean }
  push: { available: boolean }
  passkeys: { available: boolean }
  cast: { available: boolean; receiverId: string | null }
}

export interface User {
  id: string
  name: string
  role: 'owner' | 'friend' | 'guest'
  isOwner: boolean
  isAdmin: boolean
  deviceLimit: number | null
  alertMode: 'all' | 'mine' | 'off'
  timezone: string
}

export interface ActivityRow {
  key: string
  title: string
  positionMs: number
  durationMs: number
  updatedAt: number
  playing: boolean
}

export interface LeaseRef {
  leaseId: string
  generation: number
}

/** Where a player is. */
export interface Place {
  title: string
  positionMs: number
  durationMs: number
  paused: boolean
}

export interface Lease extends LeaseRef {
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

export interface LeaseRequest {
  itemId: string
  maxBitrate?: number
  audioIndex?: number
  burnInIndex?: number
  hevc?: boolean
  replaces?: LeaseRef
}

export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
  ) {
    super(message)
  }
}

/** The whole answer to a call that was refused, for the few that say more than why. */
export type Refusal = ApiError & { answer?: unknown }

export async function call<T>(method: string, path: string, body?: unknown, keepalive = false): Promise<T> {
  let response: Response
  try {
    response = await fetch(`/api${path}`, {
      method,
      keepalive,
      ...(body !== undefined && { headers: { 'Content-Type': typeof body === 'string' ? 'text/csv' : 'application/json' }, body: typeof body === 'string' ? body : JSON.stringify(body) }),
    })
  } catch {
    throw new ApiError(0, 'offline', 'Strimi cannot be reached. Check your connection.')
  }
  if (response.status === 204) return undefined as T
  const answer = (await response.json().catch(() => ({}))) as { error?: { code: string; message: string } }
  if (!response.ok) {
    throw Object.assign(new ApiError(response.status, answer.error?.code ?? 'unknown', answer.error?.message ?? 'Something went wrong.'), { answer })
  }
  return answer as T
}

/** What the shell and the player ask for. Pages ask for their own things with `call`. */
export const api = {
  capabilities: () => call<Capabilities>('GET', '/capabilities'),
  session: () => call<{ user: User | null }>('GET', '/session'),
  /** One title's name, for the player. */
  title: (id: string) => call<{ id: string; title: string }>('GET', `/titles/${id}`),
  activity: () => call<{ rows: ActivityRow[] }>('GET', '/activity'),
  preferences: () => call<Preferences>('GET', '/preferences'),
  savePreferences: (preferences: Preferences) => call<Preferences>('PUT', '/preferences', preferences),
  lease: (request: LeaseRequest) => call<Lease>('POST', '/watch/leases', request),
  progress: (lease: LeaseRef, place: Place) => call<void>('POST', '/watch/progress', { ...ref(lease), ...place }, true),
  /** Keeps a stream open while there is no place to save. */
  heartbeat: (lease: LeaseRef) => call<void>('POST', '/watch/heartbeat', ref(lease)),
  stop: (lease: LeaseRef) => call<void>('POST', '/watch/stop', ref(lease), true),
  /** For a page that is closing, which cannot wait for an answer. So its place goes along. */
  stopNow: (lease: LeaseRef, place?: Place) =>
    navigator.sendBeacon('/api/watch/stop', JSON.stringify({ ...ref(lease), progress: place && { ...ref(lease), ...place } })),
}

function ref({ leaseId, generation }: LeaseRef): LeaseRef {
  return { leaseId, generation }
}
