import {
  allowedFonts, cuesAt, parseCues, planSubtitles, skipAt, startAbr, stepAbr,
} from '@strimi/core'
import type { AbrEvent, AbrState, Bitrate, Cue, Engine, Quality, SubtitleTrack } from '@strimi/core'
import type Hls from 'hls.js'
import { batch, createMemo, createRoot, createSignal } from 'solid-js'
import { api, ApiError } from '../api.ts'
import type { Lease, LeaseRequest } from '../api.ts'
import { activity, messageOf, refreshActivity } from '../store.ts'
import { toast } from '../ui/toasts.tsx'
import type { TheatreElements } from './theatre-host.tsx'

export type Status = 'loading' | 'playing' | 'paused' | 'ended' | 'failed'
export type Playback = ReturnType<typeof createPlayback>

interface Choice {
  audioIndex?: number
  burnInIndex?: number
}

const TICK_MS = 500
const SAVE_MS = 5_000
/** Closer to the start than this is a look, not a start: not kept, not resumed. */
const RESUME_AFTER_MS = 5_000

type AirPlayVideo = HTMLVideoElement & {
  webkitEnterFullscreen?: () => void
  webkitCurrentPlaybackTargetIsWireless?: boolean
}

export const createPlayback = (elements: TheatreElements) => createRoot(() => build(elements))

function build({ root, video, canvas, track }: TheatreElements) {
  const [status, setStatus] = createSignal<Status>('loading')
  const [waiting, setWaiting] = createSignal(true)
  const [failure, setFailure] = createSignal('')
  const [lease, setLease] = createSignal<Lease>()
  const [positionMs, setPositionMs] = createSignal(0)
  const [bufferedMs, setBufferedMs] = createSignal(0)
  const [quality, setQualityChoice] = createSignal<Quality>({ mode: 'auto' })
  const [bitrate, setBitrate] = createSignal<Bitrate>()
  const [subtitle, setSubtitle] = createSignal<SubtitleTrack>()
  const [allCues, setAllCues] = createSignal<Cue[]>([])
  /** On while the browser draws the captions itself, in its own full screen. */
  const [nativeCaptions, setNativeCaptions] = createSignal(false)
  const [picture, setPicture] = createSignal({ x: 0, y: 0, width: 0, height: 0 })

  const durationMs = () => lease()?.durationMs ?? 0
  const skip = createMemo(() => skipAt(lease()?.segments ?? [], positionMs()), undefined, {
    equals: (a, b) => a?.toMs === b?.toMs && a?.label === b?.label,
  })
  const cues = createMemo(() => (nativeCaptions() ? [] : cuesAt(allCues(), positionMs())), [], {
    equals: (a, b) => a.length === b.length && a.every((cue, index) => cue === b[index]),
  })

  /** Goes up whenever what was asked for is no longer wanted. */
  let run = 0
  let itemId = ''
  let hls: Hls | undefined
  let engine: Engine = 'mse'
  let abr: AbrState | undefined
  let choice: Choice = {}
  let savedAt = 0
  let timer: ReturnType<typeof setInterval> | undefined
  /** Where to be once the new stream can be placed. */
  let startAtMs = 0
  let wantsToPlay = true
  let normalRate = 1
  let lastSeenAt: number | undefined

  const now = () => performance.now()
  const device = matchMedia('(pointer: coarse)').matches ? 'mobile' : 'desktop'

  async function open(id: string): Promise<void> {
    run += 1
    itemId = id
    choice = {}
    engine = chooseEngine()
    const row = activity.rows.find((one) => one.key === id)
    startAtMs = row && row.positionMs > RESUME_AFTER_MS && row.positionMs < row.durationMs * 0.95 ? row.positionMs : 0
    wantsToPlay = true
    batch(() => {
      setLease(undefined)
      setSubtitle(undefined)
      setAllCues([])
      setPositionMs(startAtMs)
      setBufferedMs(0)
    })
    abr = startAbr({ engine, device, quality: quality(), now: now() })
    await load()
  }

  /** Asks for a stream that fits the current choices, and plays it from `startAtMs`. */
  async function load(replacing?: Lease): Promise<void> {
    const mine = run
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
      hevc: abr?.quality.mode === 'original' && playsHevc(),
      ...(replacing && { replaces: { leaseId: replacing.leaseId, generation: replacing.generation } }),
    }
    try {
      const next = await api.lease(request).catch((error: unknown) => {
        // The old stream ended while this was asked for, so start a new one.
        if (!replacing || !(error instanceof ApiError) || error.status !== 409) throw error
        const { replaces: _, ...fresh } = request
        return api.lease(fresh)
      })
      if (mine !== run) {
        // Somebody left, or chose again. Only a lease nobody uses is stopped.
        if (next.leaseId !== lease()?.leaseId) void api.stop(next).catch(() => undefined)
        return
      }
      setLease(next)
      await attach(next.masterUrl)
      if (mine !== run) return
      await showSubtitle(subtitle() ?? (replacing ? undefined : next.subtitles.find((one) => one.isDefault)))
      clearInterval(timer)
      timer = setInterval(tick, TICK_MS)
    } catch (error) {
      if (mine === run) fail(messageOf(error))
    }
  }

  async function attach(url: string): Promise<void> {
    hls?.destroy()
    hls = undefined
    if (engine === 'native') {
      video.src = url
      video.addEventListener('loadedmetadata', () => (video.currentTime = startAtMs / 1000), { once: true })
    } else {
      const mine = run
      const { default: Player } = await import('hls.js/light')
      if (mine !== run) return
      const player = new Player({ startPosition: startAtMs / 1000, maxBufferLength: 30, backBufferLength: 30 })
      hls = player
      listen(Player, player)
      player.loadSource(url)
      player.attachMedia(video)
    }
    // Not waited for: this settles only once the picture moves, which can need the help that follows.
    if (wantsToPlay) void play()
  }

  function listen(Player: typeof Hls, player: Hls): void {
    const mine = run
    let mediaRecovered = false
    player.on(Player.Events.FRAG_BUFFERED, (_, { stats }) => {
      const ms = stats.loading.end - stats.loading.start
      if (ms <= 0 || stats.loaded === 0) return
      feed({ type: 'throughput', bitsPerSecond: (stats.loaded * 8000) / ms, bufferAheadS: bufferAhead() })
    })
    player.on(Player.Events.ERROR, (_, error) => {
      // A stream that is being replaced is refused from here on, as it should be.
      if (mine !== run) return
      const code = error.response?.code
      // Asking again cannot help, so there is no waiting for the buffer to run out.
      if (code === 401 || code === 403) return fail('This was stopped, or signed out somewhere else.')
      if (!error.fatal) return
      if (error.type === Player.ErrorTypes.MEDIA_ERROR && !mediaRecovered) {
        mediaRecovered = true
        return player.recoverMediaError()
      }
      fail('Playback stopped. Check your connection.')
    })
  }

  function fail(message: string): void {
    startAtMs = video.currentTime * 1000 || startAtMs
    clearInterval(timer)
    detach()
    batch(() => {
      setFailure(message)
      setStatus('failed')
      setWaiting(false)
    })
  }

  function detach(): void {
    hls?.destroy()
    hls = undefined
    video.pause()
    video.removeAttribute('src')
    video.load()
  }

  /** Same film, other stream: quality, language or a picture subtitle changed. */
  function reload(): void {
    const current = lease()
    if (!current) return
    if (video.readyState > 0) startAtMs = video.currentTime * 1000
    run += 1
    void load(current)
  }

  function feed(event: AbrEvent): void {
    if (!abr) return
    const step = stepAbr(abr, event, now())
    abr = step.state
    if (step.change) reload()
  }

  function tick(): void {
    feed({ type: 'tick' })
    const ranges = video.buffered
    setBufferedMs(ranges.length ? ranges.end(ranges.length - 1) * 1000 : 0)
    if (!video.paused && now() - savedAt >= SAVE_MS) void save()
    unstick()
  }

  /**
   * WebKit can lose a seek made while a stream is starting: it has the picture,
   * says it is playing and seeking, and never moves. Pausing and playing again
   * does not free it. The smallest further seek does.
   */
  function unstick(): void {
    const ready = !video.paused && !video.ended && video.readyState >= HTMLMediaElement.HAVE_FUTURE_DATA
    if (ready && video.currentTime === lastSeenAt) video.currentTime += 0.01
    lastSeenAt = ready ? video.currentTime : undefined
  }

  function bufferAhead(): number {
    const at = video.currentTime
    for (let index = 0; index < video.buffered.length; index += 1) {
      if (video.buffered.start(index) <= at + 0.1 && video.buffered.end(index) >= at) return video.buffered.end(index) - at
    }
    return 0
  }

  async function save(): Promise<void> {
    const current = lease()
    if (!current || video.readyState === 0) return
    savedAt = now()
    const at = Math.round(video.ended ? current.durationMs : video.currentTime * 1000)
    if (at < RESUME_AFTER_MS && !activity.rows.some((row) => row.key === current.itemId)) return
    await api.progress(current, current.title, at, current.durationMs).catch(() => undefined)
  }

  /** Ends this sitting. The video element stays, empty, for the next one. */
  function close(): void {
    run += 1
    clearInterval(timer)
    const current = lease()
    if (current) {
      void save()
        .then(() => api.stop(current))
        .then(refreshActivity)
        .catch(() => undefined)
    }
    detach()
    canvas.hidden = true
    abr = undefined
    batch(() => {
      setLease(undefined)
      setAllCues([])
      setSubtitle(undefined)
    })
  }

  async function play(): Promise<void> {
    wantsToPlay = true
    try {
      await video.play()
    } catch (error) {
      // The browser wants a tap first. Loading something else also lands here.
      if (error instanceof DOMException && error.name === 'NotAllowedError') setStatus('paused')
    }
  }

  function togglePlay(): void {
    if (status() === 'ended') seek(0)
    if (video.paused) return void play()
    wantsToPlay = false
    video.pause()
  }

  function seek(ms: number): void {
    const to = Math.min(Math.max(0, ms), Math.max(0, durationMs() - 250))
    startAtMs = to
    setPositionMs(to)
    if (video.readyState > 0) video.currentTime = to / 1000
  }

  function setQuality(next: Quality): void {
    setQualityChoice(next)
    abr = startAbr({ engine, device, quality: next, now: now() })
    reload()
  }

  function setAudio(index: number): void {
    choice = { ...choice, audioIndex: index }
    reload()
  }

  async function showSubtitle(next: SubtitleTrack | undefined): Promise<void> {
    const mine = run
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
    // A new lease has new addresses for the same track.
    const current = lease()
    const fresh = current?.subtitles.find((one) => one.index === next?.index)
    const now = planSubtitles(fresh)
    try {
      if (now.draw === 'stage') {
        const text = await textOf(now.url)
        if (mine !== run || subtitle() !== next) return
        setAllCues(parseCues(text))
        useTrack(now.url)
      } else if (now.draw === 'styled') {
        const { drawStyled } = await import('./styled.ts')
        if (mine !== run || subtitle() !== next) return
        canvas.hidden = false
        await drawStyled(video, canvas, now.url, allowedFonts(current?.fonts ?? []))
        if (now.captionsUrl && mine === run) useTrack(now.captionsUrl)
      }
    } catch {
      if (mine === run && subtitle() === next) {
        clearCaptions()
        setSubtitle(undefined)
        toast('Those subtitles did not load')
      }
    }
  }

  function clearCaptions(): void {
    setAllCues([])
    canvas.hidden = true
    track.track.mode = 'disabled'
    track.removeAttribute('src')
  }

  /** The same captions for full screen on an iPhone and for AirPlay. */
  function useTrack(url: string): void {
    track.src = url
    track.track.mode = nativeCaptions() ? 'showing' : 'hidden'
  }

  function captionsBelongToTheBrowser(theirs: boolean): void {
    setNativeCaptions(theirs)
    if (track.hasAttribute('src')) track.track.mode = theirs ? 'showing' : 'hidden'
  }

  function holdSpeed(rate: number | undefined): void {
    if (rate !== undefined) normalRate = video.playbackRate
    video.playbackRate = rate ?? normalRate
  }

  function toggleFullScreen(): void {
    if (document.fullscreenElement) return void document.exitFullscreen()
    const phone = video as AirPlayVideo
    if (root.requestFullscreen) root.requestFullscreen().catch(() => phone.webkitEnterFullscreen?.())
    else phone.webkitEnterFullscreen?.()
  }

  function measure(): void {
    const { clientWidth, clientHeight, videoWidth, videoHeight } = video
    const ratio = videoWidth && videoHeight ? videoWidth / videoHeight : 16 / 9
    const width = Math.min(clientWidth, clientHeight * ratio)
    const height = width / ratio
    setPicture({ x: (clientWidth - width) / 2, y: (clientHeight - height) / 2, width, height })
  }

  /** Follows the picture closely while it moves, for captions and the time. */
  function follow(): void {
    if (!video.seeking && video.readyState > 0) setPositionMs(video.currentTime * 1000)
    if (!video.paused && !video.ended) requestAnimationFrame(follow)
  }

  const on = (name: string, run: () => void): void => video.addEventListener(name, run)
  on('playing', () => {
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
    if (!lease() || video.ended || video.readyState === 0) return
    setStatus('paused')
    void save()
  })
  on('seeking', () => feed({ type: 'idle' }))
  on('seeked', follow)
  on('ended', () => {
    feed({ type: 'idle' })
    setPositionMs(durationMs())
    setStatus('ended')
    void save()
  })
  on('error', () => {
    // Without hls.js the browser reports a refused segment here.
    if (engine === 'native' && video.hasAttribute('src')) fail('Playback stopped. It may have been ended somewhere else.')
  })
  on('loadedmetadata', measure)
  on('webkitbeginfullscreen', () => captionsBelongToTheBrowser(true))
  on('webkitendfullscreen', () => captionsBelongToTheBrowser(false))
  on('webkitcurrentplaybacktargetiswirelesschanged', () =>
    captionsBelongToTheBrowser(Boolean((video as AirPlayVideo).webkitCurrentPlaybackTargetIsWireless)))
  new ResizeObserver(measure).observe(video)

  addEventListener('pagehide', () => {
    const current = lease()
    if (current) api.stopNow(current)
  })
  addEventListener('pageshow', (event) => {
    // Came back from the browser's cache, and its stream was stopped on the way out.
    if (event.persisted && lease()) {
      startAtMs = video.currentTime * 1000
      setLease(undefined)
      run += 1
      void load()
    }
  })

  return {
    video, status, waiting, failure, lease, positionMs, bufferedMs, durationMs, skip, quality, bitrate, subtitle, cues,
    picture, open, close, togglePlay, seek, setQuality, setAudio, showSubtitle, holdSpeed, toggleFullScreen,
    retry: () => {
      run += 1
      wantsToPlay = true
      abr = startAbr({ engine, device, quality: quality(), now: now() })
      void load()
    },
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

async function textOf(url: string): Promise<string> {
  const response = await fetch(url)
  if (!response.ok) throw new Error(`Subtitles answered ${response.status}`)
  return response.text()
}
