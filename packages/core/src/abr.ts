/**
 * Decides which quality to ask the server for.
 *
 * The server makes one quality at a time, so changing it restarts the stream.
 * That makes a change expensive, and every rule here exists to make few of
 * them: step down when playback is really suffering, step up only after a long
 * calm, and never more than three times in two minutes.
 */

/** Bits per second, best first. */
export const BITRATES = [10_000_000, 6_000_000, 4_000_000, 2_500_000, 1_500_000, 800_000] as const

export type Bitrate = (typeof BITRATES)[number]
/** What a person can choose. `best` is the original file, and never changes by itself. */
export type Quality = 'auto' | 'best' | 'save-data'
export type DeviceClass = 'mobile' | 'desktop'
/** `native` is a browser playing HLS by itself. It reports no throughput. */
export type Engine = 'mse' | 'native'

export const ABR = {
  startCap: { mobile: 4_000_000, desktop: 10_000_000 },
  /** Saving data starts here and never goes above it. */
  saveDataCap: 1_500_000,
  starvationMs: 2_000,
  stallWindowMs: 30_000,
  stallShare: 0.05,
  stallCount: 2,
  slowSamples: 3,
  headroom: 1.15,
  lowBufferS: 4,
  maxSwitches: 3,
  switchWindowMs: 120_000,
  cooldownMs: 12_000,
  recoveryMs: { mse: 90_000, native: 180_000 },
} as const

/**
 * Every request is for the whole film. Starting an encode later would shift
 * subtitles, scrub previews and skip markers against the picture.
 */
export const START_TIME_TICKS = 0

export type AbrEvent =
  | { type: 'playing' }
  | { type: 'stalled' }
  /** Paused, seeking or ended: waiting here says nothing about the network. */
  | { type: 'idle' }
  | { type: 'throughput'; bitsPerSecond: number; bufferAheadS: number }
  | { type: 'tick' }

export type SwitchReason = 'starved' | 'stalling' | 'slow' | 'recovered'

interface Stall {
  from: number
  /** Unset while it is still going on. */
  to?: number
}

export interface AbrState {
  readonly engine: Engine
  readonly device: DeviceClass
  readonly quality: Quality
  /** Undefined only for `best`, the original file. */
  readonly bitrate: Bitrate | undefined
  readonly stalls: readonly Stall[]
  readonly slowInARow: number
  readonly lastThroughput: number | undefined
  /** When automatic changes happened, oldest first. */
  readonly switches: readonly number[]
  readonly quietUntil: number
  readonly calmSince: number
}

export interface AbrStep {
  state: AbrState
  change?: { bitrate: Bitrate; reason: SwitchReason }
}

/** A word for how good the picture is, for people who do not think in bits. */
export function pictureTier(bitrate: Bitrate): 'high' | 'medium' | 'low' {
  if (bitrate >= 6_000_000) return 'high'
  return bitrate >= 2_500_000 ? 'medium' : 'low'
}

export function startBitrate(device: DeviceClass, hintBitsPerSecond?: number): Bitrate {
  const cap = ABR.startCap[device]
  const budget = hintBitsPerSecond === undefined ? cap : Math.min(cap, hintBitsPerSecond / ABR.headroom)
  return BITRATES.find((bitrate) => bitrate <= budget) ?? lowest
}

const lowest = BITRATES[BITRATES.length - 1] as Bitrate

export function startAbr(options: {
  engine: Engine
  device: DeviceClass
  quality: Quality
  now: number
  hintBitsPerSecond?: number
}): AbrState {
  const { engine, device, quality, now, hintBitsPerSecond } = options
  return {
    engine,
    device,
    quality,
    bitrate: { auto: startBitrate(device, hintBitsPerSecond), best: undefined, 'save-data': ABR.saveDataCap }[quality],
    stalls: [],
    slowInARow: 0,
    lastThroughput: undefined,
    switches: [],
    // Filling the first buffer looks like a stall and is not one.
    quietUntil: now + ABR.cooldownMs,
    calmSince: now,
  }
}

/** Feeds in one thing that happened. Pure: the same inputs give the same step. */
export function stepAbr(before: AbrState, event: AbrEvent, now: number): AbrStep {
  const state = record(before, event, now)
  if (now < state.quietUntil) return { state }
  const recent = state.switches.filter((at) => now - at < ABR.switchWindowMs)
  if (recent.length >= ABR.maxSwitches) return { state }

  const down = reasonToStepDown(state, now)
  // The original has no bitrate, so there is nothing below or above it to change to.
  const current = state.bitrate as Bitrate
  const bitrate = down === undefined ? stepUp(state, current, now) : stepDown(state, current, down)
  if (bitrate === undefined) return { state }
  return {
    state: {
      ...state,
      bitrate,
      stalls: [],
      slowInARow: 0,
      switches: [...recent, now],
      quietUntil: now + ABR.cooldownMs,
      calmSince: now,
    },
    change: { bitrate, reason: down ?? 'recovered' },
  }
}

function record(state: AbrState, event: AbrEvent, now: number): AbrState {
  const last = state.stalls.at(-1)
  const stalling = last !== undefined && last.to === undefined
  switch (event.type) {
    case 'tick':
      return state
    case 'stalled':
      return stalling ? state : { ...state, stalls: [...inWindow(state.stalls, now), { from: now }], calmSince: now }
    case 'playing':
    case 'idle':
      if (!stalling) return state
      return { ...state, stalls: [...state.stalls.slice(0, -1), { from: last.from, to: now }], calmSince: now }
    case 'throughput': {
      const slow =
        event.bitsPerSecond < (state.bitrate ?? 0) * ABR.headroom && event.bufferAheadS < ABR.lowBufferS
      return { ...state, slowInARow: slow ? state.slowInARow + 1 : 0, lastThroughput: event.bitsPerSecond }
    }
  }
}

function inWindow(stalls: readonly Stall[], now: number): Stall[] {
  return stalls.filter((stall) => (stall.to ?? now) > now - ABR.stallWindowMs)
}

function reasonToStepDown(state: AbrState, now: number): SwitchReason | undefined {
  const windowStart = now - ABR.stallWindowMs
  const stalls = inWindow(state.stalls, now)
  const current = stalls.at(-1)
  if (current && current.to === undefined && now - current.from >= ABR.starvationMs) return 'starved'
  const stalledMs = stalls.reduce((sum, stall) => sum + (stall.to ?? now) - Math.max(stall.from, windowStart), 0)
  if (stalls.length >= ABR.stallCount && stalledMs >= ABR.stallWindowMs * ABR.stallShare) return 'stalling'
  return state.slowInARow >= ABR.slowSamples ? 'slow' : undefined
}

/** The next one down, or further when measurements say that one will not fit. */
function stepDown(state: AbrState, current: Bitrate, reason: SwitchReason): Bitrate | undefined {
  const below = BITRATES.filter((bitrate) => bitrate < current)
  const measured = reason === 'slow' ? state.lastThroughput : undefined
  if (measured === undefined) return below[0]
  return below.find((bitrate) => bitrate * ABR.headroom <= measured) ?? below.at(-1)
}

/** The next one up, if there has been calm for long enough. */
function stepUp(state: AbrState, current: Bitrate, now: number): Bitrate | undefined {
  if (now - state.calmSince < ABR.recoveryMs[state.engine]) return undefined
  // Where the network can be measured, a calm minute is not enough evidence.
  const fits = (bitrate: Bitrate): boolean =>
    state.engine === 'native' ? bitrate <= ABR.startCap[state.device] : (state.lastThroughput ?? 0) >= bitrate * ABR.headroom
  const allowed = (bitrate: Bitrate): boolean => state.quality === 'auto' || bitrate <= ABR.saveDataCap
  return BITRATES.findLast((bitrate) => bitrate > current && allowed(bitrate) && fits(bitrate))
}
