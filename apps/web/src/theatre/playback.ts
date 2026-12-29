import {
  allowedFonts, cuesAt, fitPicture, parseCues, planSubtitles, startAbr, stepAbr,
} from '@strimi/core'
import type { AbrEvent, AbrState, Bitrate, Cue, Engine, Quality, SubtitleTrack } from '@strimi/core'
import { activeSkipMarker, ARMED, matchTrackCarryover, stepUpNext, terminalOutro } from '@strimi/core/up-next'
import type { TrackChoice, UpNextState } from '@strimi/core/up-next'
import type Hls from 'hls.js'
import { batch, createMemo, createRoot, createSignal } from 'solid-js'
import { api, ApiError } from '../api.ts'
import type { Lease, LeaseRef, LeaseRequest, Place } from '../api.ts'
import { replaceWatching, watching } from '../router.ts'
import { activity, messageOf, preferences, refreshActivity, titleOf, user } from '../store.ts'
import { settleWatch } from '../ui/data.ts'
import { toast } from '../ui/toasts.tsx'
import type { StyledTrack } from './styled.ts'
import type { TheatreElements } from './theatre-host.tsx'

export type Status = 'loading' | 'playing' | 'paused' | 'ended' | 'failed'
export type Playback = ReturnType<typeof createPlayback>

interface Choice {
  audioIndex?: number
  burnInIndex?: number
}

const TICK_MS = 500
const SAVE_MS = 5_000
/**
 * How long a segment may take to begin. A large film can need this long to get
 * going, and asking again would make the media server start over.
 */
const FIRST_BYTE_MS = 60_000
/** The server closes a stream after 90 seconds without a word from its player. */
const HEARTBEAT_MS = 30_000
/** Closer to the start than this is a look, not a start: not kept, not resumed. */
const RESUME_AFTER_MS = 5_000

type AirPlayVideo = HTMLVideoElement & {
  webkitSupportsFullscreen?: boolean
  webkitDisplayingFullscreen?: boolean
  webkitEnterFullscreen?: () => void
  webkitExitFullscreen?: () => void
  webkitCurrentPlaybackTargetIsWireless?: boolean
}

export const createPlayback = (elements: TheatreElements) => createRoot(() => build(elements))

function build({ root, video, canvas }: TheatreElements) {
  const [status, setStatus] = createSignal<Status>('loading')
  const [waiting, setWaiting] = createSignal(true)
  const [failure, setFailure] = createSignal('')
  const [lease, setLease] = createSignal<Lease>()
  const [title, setTitle] = createSignal('')
  const [positionMs, setPositionMs] = createSignal(0)
  const [bufferedMs, setBufferedMs] = createSignal(0)
  const [quality, setQualityChoice] = createSignal<Quality>('auto')
  const [bitrate, setBitrate] = createSignal<Bitrate>()
  const [subtitle, setSubtitle] = createSignal<SubtitleTrack>()
  /** On when a styled track is shown as plain captions, in the size and look somebody chose. */
  const [plain, setPlain] = createSignal(false)
  const [allCues, setAllCues] = createSignal<Cue[]>([])
  /** On while the browser draws the captions itself, in its own full screen. */
  const [nativeCaptions, setNativeCaptions] = createSignal(false)
  const [picture, setPicture] = createSignal({ x: 0, y: 0, width: 0, height: 0 })
  const [canFullScreen, setCanFullScreen] = createSignal(false)

  const durationMs = () => lease()?.durationMs ?? 0
  const [upNext, setUpNext] = createSignal<UpNextState>(ARMED)
  const [tapToPlay, setTapToPlay] = createSignal('')
  const skip = createMemo(() => activeSkipMarker(lease()?.segments ?? [], positionMs(), durationMs(), Boolean(lease()?.nextEpisode)), undefined, {
    equals: (a, b) => a?.toMs === b?.toMs && a?.label === b?.label,
  })
  const cues = createMemo(() => (nativeCaptions() ? [] : cuesAt(allCues(), positionMs())), [], {
    equals: (a, b) => a.length === b.length && a.every((cue, index) => cue === b[index]),
  })

  /** Goes up whenever what was asked for is no longer wanted. */
  let run = 0
  /** The lease the server still keeps open for this player. There is never more than one. */
  let held: LeaseRef | undefined
  /** On while the open stream is being replaced. Its name is out of date from then on. */
  let swapping = false
  /** Settles once every place sent so far has arrived. A stream that has already gone refuses them. */
  let placesSent: Promise<unknown> = Promise.resolve()
  let itemId = ''
  let hls: Hls | undefined
  let engine: Engine = 'mse'
  let abr: AbrState | undefined
  let choice: Choice = {}
  let savedAt = 0
  let confirmedPause: { itemId: string; positionMs: number } | undefined
  let moved = false
  let saveSeq = 0
  let queuedSave: { seq: number; stream: LeaseRef; at: Place; forItem: string } | undefined
  let saving = false
  /** By the clock on the wall, which goes on while a laptop sleeps. */
  let heardAt = 0
  let timer: ReturnType<typeof setInterval> | undefined
  /** Where to be once the new stream can be placed. */
  let startAtMs = 0
  /** On until the server has said where this person left off. */
  let opening = false
  let wantsToPlay = true
  let normalRate = 1
  let startup: AbortController | undefined
  let hevcFailed = false
  let usingHevc = false
  let released = Promise.resolve()
  const pending = new Set<Promise<Lease | undefined>>()
  let frame = 0
  let styled: StyledTrack | undefined
  /** Goes up whenever other subtitles are asked for, or the same ones another way. */
  let asked = 0
  let manualSubtitle = false
  let chooseDefault = false
  let reconnected = false
  let reconnecting = false
  let stalledAt: number | undefined
  const tracks = new Map<number, HTMLTrackElement>()

  const now = () => performance.now()
  const phone = video as AirPlayVideo
  const device = matchMedia('(pointer: coarse)').matches ? 'mobile' : 'desktop'

  let handsFree = 0
  let carried: TrackChoice | undefined
  let episodeLabel = ''
  let advancing = false
  let warmed = false
  let interrupted = false
  let countdown: ReturnType<typeof setInterval> | undefined
  let lastTick = 0

  function interact(): void {
    handsFree = 0
  }

  function updateOffer(dismiss = false): void {
    const current = lease()
    if (!current || advancing || status() === 'failed') return
    if (upNext().phase === 'binge-guard' && !dismiss) return
    const { nextEpisode, nextEpisodeGap, finale, segments, durationMs } = current
    const ended = status() === 'ended'
    const time = now()
    const step = stepUpNext(upNext(), {
      offer: nextEpisodeGap ? 'gap' : finale ? 'finale' : nextEpisode ? 'next' : undefined,
      positionMs: positionMs(), durationMs, outro: terminalOutro(segments, durationMs), ended,
      autoPlayNext: preferences().autoPlayNext, handsFree, warmed, dismiss,
      nativeFullscreen: Boolean(phone.webkitDisplayingFullscreen), documentHidden: document.hidden,
      paused: interrupted || swapping || (upNext().phase !== 'hidden' && Boolean(root.querySelector('.up-next :focus, .scrub-preview')))
        || (!ended && (waiting() || video.paused || video.seeking || status() !== 'playing')),
      elapsedMs: time - lastTick,
    })
    lastTick = time
    if (step.action === 'prewarm-image') {
      warmed = true
      if (nextEpisode?.stillUrl) new Image().src = nextEpisode.stillUrl
    }
    if (step.action === 'advance' && nextEpisode) return void advanceTo(nextEpisode.itemId, { handsFree: true })
    if (step.state.phase !== upNext().phase || step.state.remainingMs !== upNext().remainingMs) setUpNext(step.state)
  }

  // A hidden tab may stop running timers until it is visible again.
  document.addEventListener('visibilitychange', () => updateOffer())

  function pauseOffer(value: boolean): void {
    interrupted = value
    updateOffer()
  }

  function finish(): void {
    const current = lease()
    if (current) save({ title: current.title, durationMs: current.durationMs, positionMs: current.durationMs, paused: false })
  }

  async function advanceTo(id: string, options: { handsFree: boolean }): Promise<void> {
    const current = lease()
    const next = current?.nextEpisode
    if (!current || !next || current.itemId === id || next.itemId !== id || current.nextEpisodeGap || current.finale || advancing) return
    advancing = true
    const mine = ++run
    const tracks = { audio: current.audio.find((one) => one.selected), subtitle: subtitle(), plain: plain() }
    clearInterval(countdown)
    clearInterval(timer)
    cancelAnimationFrame(frame)
    cancelStartup()
    setUpNext(ARMED)
    finish()
    const stopped = release()
    video.pause()
    setStatus('loading')
    setWaiting(true)
    await stopped
    if (mine !== run || watching() !== current.itemId) return
    handsFree = options.handsFree ? handsFree + 1 : 0
    carried = tracks
    episodeLabel = `S${next.seasonNumber} E${next.episodeNumber}`
    settleWatch(true)
    // The host observes the replacement and opens the new ID on this same element.
    replaceWatching(id, [next.seriesTitle, episodeLabel, next.title].filter(Boolean).join(' · '), next.tmdbId ? {
      mediaType: 'tv', tmdbId: next.tmdbId, seasonNumber: next.seasonNumber, episodeNumber: next.episodeNumber,
    } : undefined)
  }

  async function open(id: string): Promise<void> {
    if (itemId === id) return
    if (itemId && !advancing) {
      save()
      void release()
      interact()
    }
    advancing = false
    clearInterval(countdown)
    clearInterval(timer)
    cancelAnimationFrame(frame)
    cancelStartup()
    clearCaptions()
    warmed = false
    setUpNext(ARMED)
    setTapToPlay('')
    run += 1
    itemId = id
    if (!carried) manualSubtitle = false
    chooseDefault = false
    reconnecting = false
    reconnected = false
    stalledAt = undefined
    removeTracks()
    choice = {}
    engine = chooseEngine()
    opening = true
    startAtMs = 0
    wantsToPlay = true
    confirmedPause = undefined
    moved = false
    hevcFailed = false
    saveSeq += 1
    batch(() => {
      setLease(undefined)
      setSubtitle(undefined)
      setPlain(false)
      setAllCues([])
      setPositionMs(0)
      setBufferedMs(0)
      setTitle(titleOf(id)?.title ?? '')
    })
    abr = startAbr({ engine, device, quality: quality(), now: now() })
    if (!title()) void nameIt(id)
    await load()
  }

  /** The list of titles has an end, and an address can lead past it. */
  async function nameIt(id: string): Promise<void> {
    const found = await api.title(id).catch(() => undefined)
    if (found && itemId === id && !title()) setTitle(found.title)
  }

  /**
   * Asks for a stream that fits the current choices, and plays it from
   * `startAtMs`. The stream already open, if there is one, is replaced by it.
   */
  async function load(): Promise<void> {
    const mine = run
    const replacing = held
    swapping = replacing !== undefined
    const first = !lease()
    batch(() => {
      if (!replacing) setStatus('loading')
      setWaiting(true)
      setFailure('')
      setBitrate(abr?.bitrate)
    })
    const request: LeaseRequest = {
      itemId,
      ...choice,
      ...(abr?.bitrate !== undefined && { maxBitrate: abr.bitrate }),
      hevc: !hevcFailed && abr?.quality === 'best' && playsHevc(),
      ...(replacing && { replaces: { leaseId: replacing.leaseId, generation: replacing.generation } }),
    }
    try {
      await (replacing ? placesSent : released)
      if (mine !== run) return
      // What is already here plays on. More of the old stream would be refused or thrown away.
      hls?.stopLoad()
      const acquisition = api.lease(request).catch((error: unknown) => {
        // A choice made just before this one overtook the old stream, so start a new one.
        // A stream that somebody ended stays ended.
        if (mine !== run || !replacing || !(error instanceof ApiError) || error.code !== 'lease_replaced') throw error
        const { replaces: _, ...fresh } = request
        return api.lease(fresh)
      })
      // A lease may arrive after Back. Include its stop in the same settlement.
      const settled = acquisition.then(async (next) => {
        if (mine !== run) {
          await api.stop(next)
          return undefined
        }
        held = next
        return next
      })
      pending.add(settled)
      const next = await settled.finally(() => pending.delete(settled))
      if (!next || mine !== run) return
      usingHevc = Boolean(request.hevc)
      heardAt = Date.now()
      swapping = false
      if (opening) {
        opening = false
        startAtMs = next.resumeMs > RESUME_AFTER_MS ? next.resumeMs : 0
        setPositionMs(startAtMs)
      }
      if (carried) {
        const matched = matchTrackCarryover(carried, next)
        const selected = matched.subtitle ?? (carried.subtitle ? next.subtitles.find((one) => one.isDefault) : undefined)
        carried = undefined
        setSubtitle(selected)
        setPlain(matched.plain && selected?.kind === 'styled' && Boolean(selected.captionsUrl))
        // Audio and picture subtitles are baked into the stream. Resolve the
        // new file's indexes before attaching even the first frame.
        if (matched.audio && !matched.audio.selected) choice.audioIndex = matched.audio.index
        if (selected?.kind === 'image') choice.burnInIndex = selected.index
        setLease(next)
        if (choice.audioIndex !== undefined || choice.burnInIndex !== undefined) return load()
      } else if (first || chooseDefault) {
        chooseDefault = false
        setSubtitle(next.subtitles.find((one) => one.isDefault))
      }
      installTracks(next)
      setTitle(next.title)
      setLease(next)
      clearInterval(countdown)
      if (next.nextEpisode || next.nextEpisodeGap || next.finale) {
        lastTick = now()
        countdown = setInterval(updateOffer, 100)
      }
      await attach(next.masterUrl)
      if (mine !== run) return
      await showSubtitle(subtitle())
      if (mine !== run || !held) return
      clearInterval(timer)
      timer = setInterval(tick, TICK_MS)
    } catch (error) {
      if (mine === run) fail(messageOf(error))
    }
  }

  async function attach(url: string): Promise<void> {
    hls?.destroy()
    hls = undefined
    const mine = run
    cancelStartup()
    startup = new AbortController()
    const once = { once: true, signal: startup.signal }
    if (engine === 'native') {
      video.addEventListener('loadedmetadata', () => {
        if (mine !== run) return
        startup = undefined
        video.currentTime = startAtMs / 1000
        if (wantsToPlay) void play()
      }, once)
      video.src = url
      video.load()
      return
    }
    const { default: Player } = await import('hls.js/light')
    if (mine !== run) return
    const { default: patience } = Player.DefaultConfig.fragLoadPolicy
    const player = new Player({
      startPosition: startAtMs / 1000, maxBufferLength: 30, backBufferLength: 30,
      fragLoadPolicy: { default: { ...patience, maxTimeToFirstByteMs: FIRST_BYTE_MS } },
    })
    hls = player
    listen(Player, player)
    // Starting before the first decoded frame can make the gap controller
    // seek while the decoder is still preparing the first sample.
    video.addEventListener('loadeddata', () => {
      if (mine !== run) return
      startup = undefined
      if (wantsToPlay) void play()
    }, once)
    player.loadSource(url)
    player.attachMedia(video)
  }

  function listen(Player: typeof Hls, player: Hls): void {
    const mine = run
    let mediaRecovered = false
    player.on(Player.Events.MEDIA_ATTACHED, () => {
      if (mediaRecovered && mine === run && wantsToPlay && video.paused) void play()
    })
    player.on(Player.Events.FRAG_BUFFERED, (_, { stats }) => {
      if (mine !== run) return
      const ms = stats.loading.end - stats.loading.start
      if (ms <= 0 || stats.loaded === 0) return
      feed({ type: 'throughput', bitsPerSecond: (stats.loaded * 8000) / ms, bufferAheadS: bufferAhead() })
    })
    player.on(Player.Events.ERROR, (_, error) => {
      // A stream that is being replaced is refused from here on, as it should be.
      if (mine !== run) return
      const code = error.response?.code
      // Asking again cannot help, so there is no waiting for the buffer to run out.
      if (code === 401 || code === 403) return void refused('This was stopped, or signed out somewhere else.')
      if (!error.fatal) return
      if (error.type === Player.ErrorTypes.MEDIA_ERROR && usingHevc && retryCodec()) return
      if (error.type === Player.ErrorTypes.MEDIA_ERROR && !mediaRecovered) {
        mediaRecovered = true
        return player.recoverMediaError()
      }
      reconnect()
    })
  }

  /** Replace the current generation once. A revoked lease cannot be restarted this way. */
  function reconnect(): void {
    if (!held || swapping || advancing || video.ended) return
    if (reconnecting) return
    if (reconnected) return fail('Playback stopped. Check your connection.')
    reconnecting = true
    reconnected = true
    stalledAt = undefined
    const mine = run
    const resume = () => {
      clearTimeout(expiry)
      removeEventListener('online', resume)
      reconnecting = false
      if (mine !== run || !held || swapping || advancing) return
      if (!navigator.onLine) return fail('Playback stopped. Check your connection.')
      reload()
    }
    const expiry = setTimeout(resume, 12_000)
    if (navigator.onLine) resume()
    else addEventListener('online', resume, { once: true })
  }

  /** A refused stream was ended by somebody, or only left alone for too long. The server knows which. */
  async function refused(message: string, recover = false): Promise<void> {
    const mine = run
    hls?.stopLoad()
    const answer = held && (await api.heartbeat(held).catch((error: unknown) => error))
    if (mine !== run) return
    if (hasLapsed(answer)) renew()
    else if (recover && (!(answer instanceof ApiError) || !answer.status || answer.status >= 500)) reconnect()
    else fail(message)
  }

  /** After a sleep the stream is gone. A new one carries on from the same place. */
  function renew(): void {
    startAtMs = placeMs()
    wantsToPlay = !video.paused
    held = undefined
    run += 1
    void load()
    if (!wantsToPlay) setStatus('paused')
  }

  /** Sends what keeps the stream open, and sees to it when that comes too late. */
  function tellStream(stream: LeaseRef | undefined, send: (stream: LeaseRef) => Promise<void>): Promise<boolean> {
    if (!stream) return Promise.resolve(false)
    heardAt = Date.now()
    return send(stream).then(
      () => true,
      (error: unknown) => {
        if (held === stream && !swapping && hasLapsed(error)) renew()
        return false
      },
    )
  }

  function tell(send: (stream: LeaseRef) => Promise<void>): Promise<boolean> {
    return tellStream(held, send)
  }

  function retryCodec(): boolean {
    const code = video.error?.code
    if (code !== MediaError.MEDIA_ERR_DECODE && code !== MediaError.MEDIA_ERR_SRC_NOT_SUPPORTED) return false
    if (swapping || !held) return true
    if (!usingHevc || hevcFailed) reconnect()
    else {
      hevcFailed = true
      reload()
    }
    return true
  }

  function fail(message: string): void {
    run += 1
    startAtMs = placeMs()
    clearInterval(timer)
    clearInterval(countdown)
    setUpNext(ARMED)
    void release()
    detach()
    batch(() => {
      setFailure(message)
      setStatus('failed')
      setWaiting(false)
    })
  }

  /** Where the film is. A stream that has just been attached still says 0. */
  const placeMs = (): number => video.readyState > 0 ? video.currentTime * 1000 : startAtMs

  function cancelStartup(): void {
    startup?.abort()
    startup = undefined
  }

  function detach(): void {
    cancelStartup()
    hls?.destroy()
    hls = undefined
    video.pause()
    video.removeAttribute('src')
    video.load()
  }

  /**
   * Same film, other stream: quality, language or a picture subtitle changed.
   * With nothing playing, the choice is kept for when something does.
   */
  function reload(): void {
    if (advancing || !itemId || status() === 'ended' || status() === 'failed') return
    startAtMs = video.readyState ? placeMs() : positionMs()
    save()
    run += 1
    void load()
  }

  /** Plays from `startAtMs` after an end or a failure, when no stream is open. */
  function restart(): void {
    reconnecting = false
    reconnected = false
    run += 1
    wantsToPlay = true
    abr = startAbr({ engine, device, quality: quality(), now: now() })
    setStatus('loading')
    void load()
  }

  /** Lets go of the open stream, once the place in the film is saved. */
  function release(): Promise<void> {
    const current = held
    held = undefined
    swapping = false
    if (current) released = placesSent.then(() => api.stop(current)).catch(() => undefined)
    return released
  }

  function feed(event: AbrEvent): void {
    if (!abr) return
    const step = stepAbr(abr, event, now())
    abr = step.state
    if (step.change) reload()
  }

  function tick(): void {
    if (waiting() && !video.paused && !video.seeking && !swapping && !startup && !phone.webkitCurrentPlaybackTargetIsWireless) {
      stalledAt ??= now()
      if (now() - stalledAt >= 12_000) return reconnect()
    } else stalledAt = undefined
    feed({ type: 'tick' })
    setBufferedMs(bufferEnd() * 1000)
    if (!video.paused && now() - savedAt >= SAVE_MS) save()
    if (Date.now() - heardAt >= HEARTBEAT_MS) void tell(api.heartbeat)
  }

  const bufferAhead = (): number => Math.max(0, bufferEnd() - video.currentTime)

  function bufferEnd(): number {
    const at = video.currentTime
    const ranges = video.buffered
    for (let index = 0; index < ranges.length; index += 1) {
      if (ranges.start(index) <= at && at <= ranges.end(index)) return ranges.end(index)
    }
    return 0
  }

  /** Where the film is now, unless that is not worth keeping or not known. */
  function place(): Place | undefined {
    const current = lease()
    if (!current || !held || swapping || video.readyState === 0) return
    const { title, durationMs } = current
    const positionMs = Math.round(video.ended ? durationMs : placeMs())
    const isLook = positionMs < RESUME_AFTER_MS && !current.resumeMs && !activity().some((row) => row.key === current.itemId)
    return isLook ? undefined : { title, positionMs, durationMs, paused: video.paused }
  }

  const unchangedPause = (at: Place): boolean =>
    !moved || Boolean(confirmedPause && at.paused && confirmedPause.itemId === itemId)

  async function drainSaves(): Promise<void> {
    try {
      while (queuedSave) {
        const next = queuedSave
        queuedSave = undefined
        const ok = await tellStream(next.stream, (stream) => api.progress(stream, next.at))
        if (ok && next.seq === saveSeq && next.at.paused) {
          confirmedPause = { itemId: next.forItem, positionMs: next.at.positionMs }
        }
      }
    } finally {
      saving = false
    }
  }

  function save(completed?: Place): void {
    savedAt = now()
    const at = completed ?? place()
    if (!at || !held || (!completed && unchangedPause(at))) return
    const seq = ++saveSeq
    queuedSave = { seq, stream: held, at, forItem: itemId }
    if (!saving) {
      saving = true
      placesSent = drainSaves()
    }
  }

  /** Ends this sitting. The video element stays, empty, for the next one. */
  async function close(): Promise<void> {
    if (!itemId) return
    clearInterval(countdown)
    advancing = false
    carried = undefined
    episodeLabel = ''
    interrupted = false
    interact()
    setUpNext(ARMED)
    setTapToPlay('')
    const viewer = user()
    run += 1
    clearInterval(timer)
    cancelAnimationFrame(frame)
    save()
    confirmedPause = undefined
    moved = false
    saveSeq += 1
    const stopped = release()
    void leaveFullScreen()
    detach()
    itemId = ''
    abr = undefined
    batch(() => {
      clearCaptions()
      removeTracks()
      setLease(undefined)
      setSubtitle(undefined)
    })
    await Promise.allSettled([stopped, ...pending])
    if (!viewer || viewer.id !== user()?.id) return
    settleWatch(false)
    void refreshActivity().catch(() => undefined)
  }

  async function play(): Promise<void> {
    const mine = run
    wantsToPlay = true
    try {
      await video.play()
    } catch (error) {
      // The browser wants a tap first. Loading something else also lands here.
      if (mine === run && error instanceof DOMException && error.name === 'NotAllowedError') {
        setWaiting(false)
        setStatus('paused')
        setTapToPlay(episodeLabel)
      }
    }
  }

  function togglePlay(): void {
    if (advancing) return
    interact()
    if (status() === 'ended') return seek(0)
    if (startup) return
    if (video.paused) return void play()
    wantsToPlay = false
    video.pause()
  }

  function seek(ms: number): void {
    if (advancing) return
    interact()
    const last = Math.max(0, durationMs() - 250)
    const to = Math.min(Math.max(0, ms), last)
    const over = status() === 'ended'
    if (over && to === last) return
    startAtMs = to
    setPositionMs(to)
    moved = true
    confirmedPause = undefined
    if (over) {
      setUpNext(ARMED)
      return restart()
    }
    if (video.readyState > 0) video.currentTime = to / 1000
  }

  function setQuality(next: Quality): void {
    setQualityChoice(next)
    abr = startAbr({ engine, device, quality: next, now: now() })
    reload()
  }

  function setAudio(index: number): void {
    chooseDefault = !manualSubtitle
    choice = chooseDefault ? { audioIndex: index } : { ...choice, audioIndex: index }
    reload()
  }

  /** Somebody's own choice. A styled track starts out the way it was made. */
  function setSubtitles(next: SubtitleTrack | undefined): void {
    manualSubtitle = true
    chooseDefault = false
    setPlain(false)
    void showSubtitle(next)
  }

  function setPlainSubtitles(on: boolean): void {
    setPlain(on)
    void showSubtitle(subtitle())
  }

  async function showSubtitle(next: SubtitleTrack | undefined): Promise<void> {
    const mine = run
    asked += 1
    const wanted = asked
    const late = (): boolean => mine !== run || wanted !== asked
    const plan = planSubtitles(next)
    const burnIn = plan.draw === 'burn-in' ? plan.index : undefined
    setSubtitle(next)
    if (choice.burnInIndex !== burnIn) {
      const { burnInIndex: _, ...others } = choice
      choice = burnIn === undefined ? others : { ...others, burnInIndex: burnIn }
      clearCaptions()
      return reload()
    }
    clearCaptions()
    // The addresses work for as long as the stream is open.
    if (!held) return
    // A new lease has new addresses for the same track.
    const current = lease()
    const fresh = current?.subtitles.find((one) => one.index === next?.index)
    setSubtitle(fresh)
    syncTracks()
    const now = planSubtitles(fresh, { styled: !plain() })
    try {
      if (now.draw === 'stage') {
        const text = await textOf(now.url)
        if (late()) return
        setAllCues(parseCues(text))
      } else if (now.draw === 'styled') {
        const { openStyled } = await import('./styled.ts')
        if (late()) return
        const opened = await openStyled(canvas, now.url, allowedFonts(current?.fonts ?? []), drawStyled)
        if (late()) return opened.close()
        styled = opened
        canvas.hidden = nativeCaptions()
        // At once, because a paused film has no next frame to wait for.
        drawStyled()
      }
    } catch {
      if (!late()) {
        if (now.draw === 'styled' && now.captionsUrl) return setPlainSubtitles(true)
        clearCaptions()
        setSubtitle(undefined)
        syncTracks()
        toast('Those subtitles did not load')
      }
    }
  }

  function clearCaptions(): void {
    setAllCues([])
    styled?.close()
    styled = undefined
    canvas.hidden = true
  }

  function removeTracks(): void {
    for (const track of tracks.values()) track.remove()
    tracks.clear()
  }

  function installTracks(current: Lease): void {
    removeTracks()
    for (const one of current.subtitles) {
      const url = one.captionsUrl ?? (one.kind === 'text' && one.url)
      if (!url) continue
      const element = document.createElement('track')
      element.kind = 'subtitles'
      element.label = one.label
      element.srclang = one.language || 'und'
      element.src = url
      tracks.set(one.index, element)
      video.append(element)
    }
    syncTracks()
  }

  function syncTracks(): void {
    for (const [index, element] of tracks) {
      const mode = index !== subtitle()?.index ? 'disabled' : nativeCaptions() ? 'showing' : 'hidden'
      if (element.track.mode !== mode) element.track.mode = mode
    }
  }

  video.textTracks.addEventListener('change', () => {
    if (!nativeCaptions() || !held || swapping || startup) return
    const picked = lease()?.subtitles.find((one) => tracks.get(one.index)?.track.mode === 'showing')
    if (picked?.index !== subtitle()?.index && (picked || tracks.has(subtitle()?.index ?? -1))) setSubtitles(picked)
  })

  function captionsBelongToTheBrowser(theirs: boolean): void {
    setNativeCaptions(theirs)
    canvas.hidden = theirs || !styled
    syncTracks()
  }

  function holdSpeed(rate: number | undefined): void {
    if (rate !== undefined) normalRate = video.playbackRate
    video.playbackRate = rate ?? normalRate
  }

  /** Nothing here may throw: a browser can refuse for reasons of its own. */
  async function toggleFullScreen(): Promise<void> {
    if (document.fullscreenElement || phone.webkitDisplayingFullscreen) return leaveFullScreen()
    try {
      if (document.fullscreenEnabled) return await root.requestFullscreen()
    } catch { /* The phone's own player may still be there. */ }
    try {
      if (phone.webkitSupportsFullscreen) phone.webkitEnterFullscreen?.()
    } catch { /* It is not ready yet. */ }
  }

  async function leaveFullScreen(): Promise<void> {
    try {
      if (phone.webkitDisplayingFullscreen) phone.webkitExitFullscreen?.()
      if (document.fullscreenElement) await document.exitFullscreen()
    } catch { /* It was already closing. */ }
  }

  function measure(): void {
    const inVideo = fitPicture(
      { width: video.clientWidth, height: video.clientHeight },
      { width: video.videoWidth, height: video.videoHeight },
    )
    // The captions are placed in the player, and the video can start further down in it.
    setPicture({ ...inVideo, x: inVideo.x + video.offsetLeft, y: inVideo.y + video.offsetTop })
    drawStyled()
  }

  function drawStyled(): void {
    try {
      styled?.draw(video.currentTime * 1000, picture())
    } catch {
      if (subtitle()?.captionsUrl) setPlainSubtitles(true)
      else {
        clearCaptions()
        setSubtitle(undefined)
        toast('Those subtitles did not load')
      }
    }
  }

  /** Follows the picture closely while it moves, for captions and the time. */
  function follow(): void {
    // Started from several events. Only one may be waiting for the next frame.
    cancelAnimationFrame(frame)
    if (!video.seeking && video.readyState > 0) {
      setPositionMs(video.currentTime * 1000)
      drawStyled()
    }
    if (!video.paused && !video.ended) frame = requestAnimationFrame(follow)
  }

  const on = (name: string, run: () => void): void => video.addEventListener(name, run)
  on('playing', () => {
    if (advancing || !held) return
    wantsToPlay = true
    setTapToPlay('')
    moved = true
    confirmedPause = undefined
    batch(() => {
      setStatus('playing')
      setWaiting(false)
    })
    feed({ type: 'playing' })
    follow()
  })
  on('waiting', () => {
    setWaiting(true)
    if (!video.seeking && !video.paused) feed({ type: 'stalled' })
  })
  on('canplay', () => setWaiting(false))
  on('pause', () => {
    feed({ type: 'idle' })
    if (!held || swapping || video.ended || video.readyState === 0) return
    if (status() === 'playing' && !startup) interact()
    if (!video.error && !startup && !reconnecting) wantsToPlay = false
    setStatus('paused')
    save()
  })
  on('seeking', () => feed({ type: 'idle' }))
  on('seeked', () => {
    if (Math.abs(Math.round(video.currentTime * 1000) - (confirmedPause?.positionMs ?? startAtMs)) >= 500) {
      moved = true
      confirmedPause = undefined
    }
    startAtMs = placeMs()
    follow()
  })
  on('ended', () => {
    if (!held || swapping || advancing || !video.ended) return
    moved = true
    confirmedPause = undefined
    feed({ type: 'idle' })
    clearInterval(timer)
    setPositionMs(durationMs())
    setStatus('ended')
    if (phone.webkitDisplayingFullscreen) void leaveFullScreen()
    finish()
    void release()
    updateOffer()
  })
  on('error', () => {
    if (!held || swapping || advancing) return
    if (video.error?.code === MediaError.MEDIA_ERR_NETWORK) return reconnect()
    if (retryCodec()) return
    // Without hls.js the browser reports a refused segment here.
    if (engine === 'native' && video.hasAttribute('src')) void refused('Playback stopped. It may have been ended somewhere else.', true)
  })
  // An iPhone knows whether the video can fill the screen only once it has one.
  const checkFullScreen = (): void => void setCanFullScreen(document.fullscreenEnabled || phone.webkitSupportsFullscreen === true)
  checkFullScreen()
  on('loadedmetadata', () => {
    measure()
    checkFullScreen()
  })
  on('resize', measure)
  on('webkitbeginfullscreen', () => {
    captionsBelongToTheBrowser(true)
    updateOffer()
  })
  on('webkitendfullscreen', () => captionsBelongToTheBrowser(Boolean(phone.webkitCurrentPlaybackTargetIsWireless)))
  on('webkitcurrentplaybacktargetiswirelesschanged', () =>
    captionsBelongToTheBrowser(Boolean(phone.webkitCurrentPlaybackTargetIsWireless || phone.webkitDisplayingFullscreen)))
  new ResizeObserver(measure).observe(video)

  addEventListener('pagehide', () => {
    if (!held) return
    hls?.stopLoad()
    const at = place()
    api.stopNow(held, at && !unchangedPause(at) ? at : undefined)
  })
  addEventListener('pageshow', (event) => {
    // Came back from the browser's cache, and its stream was stopped on the way out.
    if (event.persisted && lease()) {
      startAtMs = placeMs()
      held = undefined
      if (status() !== 'ended') restart()
    }
  })

  return {
    video, status, waiting, failure, lease, title, positionMs, bufferedMs, durationMs, skip, quality, bitrate, subtitle, plain, cues,
    picture, open, close, togglePlay, seek, setQuality, setAudio, setSubtitles, setPlainSubtitles, holdSpeed, canFullScreen,
    toggleFullScreen, retry: restart, upNext, advanceTo, interact, pauseOffer, dismiss: () => updateOffer(true),
    tapToPlay, play,
  }
}

/**
 * Safari plays HLS itself, which is what AirPlay and a locked phone need.
 * Chrome now says it can too, but only hls.js can report throughput there.
 */
function chooseEngine(): Engine {
  const video = document.createElement('video')
  const apple = navigator.vendor.startsWith('Apple')
  return apple && video.canPlayType('application/vnd.apple.mpegurl') !== '' ? 'native' : 'mse'
}

const playsHevc = (): boolean =>
  document.createElement('video').canPlayType('video/mp4; codecs="hvc1.2.4.L153.B0"') === 'probably'

const hasLapsed = (error: unknown): boolean => error instanceof ApiError && error.code === 'stream_lapsed'

async function textOf(url: string): Promise<string> {
  const response = await fetch(url)
  if (!response.ok) throw new Error(`Subtitles answered ${response.status}`)
  return response.text()
}
