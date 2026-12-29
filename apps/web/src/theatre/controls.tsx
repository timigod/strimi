import '../styles/forms.css'
import '../styles/player.css'
import {
  captionRoom, GESTURE_IDLE, GESTURES, pictureTier, stepGesture, trickplayFrame,
} from '@strimi/core'
import type { GestureEvent, GestureState, Quality } from '@strimi/core'
import { batch, createEffect, createMemo, createSignal, For, onCleanup, onMount, Show, untrack } from 'solid-js'
import type { JSX } from 'solid-js'
import { pathTo } from '@strimi/core/routes'
import { dayWords } from '@strimi/core/wording'
import { call } from '../api.ts'
import { land, leaveWatching, route } from '../router.ts'
import { capabilities, messageOf } from '../store.ts'
import { Art, labelOf, routeOf } from '../ui/cards.tsx'
import { refreshTitles, today } from '../ui/data.ts'
import { platform } from '../ui/guides.ts'
import { VideoProblem } from '../ui/video-problem.tsx'
import * as icons from '../ui/icons.tsx'
import { clock, OtherPlayer, Segments, share } from '../ui/parts.tsx'
import { SubtitleControls, SubtitleStage } from '../ui/subtitles.tsx'
import type { Playback } from './playback.ts'

const HIDE_MS = 3_000
/** Shorter waits, such as those after a skip, leave the buttons where they are. */
const SPINNER_AFTER_MS = 250
/** How far in from either side a touch may be the hand that holds the phone. */
const EDGE_PX = 20
type Panel = 'subtitles' | 'quality'

export function Controls(props: { playback: Playback; root: HTMLElement }): JSX.Element {
  const { playback } = props
  const video = playback.video
  const volumeControl = platform() !== 'ios'
  const [level, setLevel] = createSignal(video.volume)
  const [muted, setMuted] = createSignal(video.muted)
  const picker = (video as HTMLVideoElement & { webkitShowPlaybackTargetPicker?: () => void }).webkitShowPlaybackTargetPicker
  const [airPlay, setAirPlay] = createSignal(Boolean(picker) && !('WebKitPlaybackTargetAvailabilityEvent' in window))
  const toggleMute = () => {
    if (!video.volume) return volume(0.1)
    video.muted = !video.muted
  }
  const volume = (next: number) => {
    video.volume = Math.max(0, Math.min(100, Math.round(next * 100))) / 100
    video.muted = !video.volume
  }
  onMount(() => {
    const changed = () => {
      setLevel(video.volume)
      setMuted(video.muted)
      try { localStorage.setItem('strimi-sound', JSON.stringify([video.volume, video.muted])) } catch { /* Private browsing. */ }
    }
    if (volumeControl) {
      try {
        const [value, silent] = JSON.parse(localStorage.getItem('strimi-sound') ?? '[]')
        if (Number.isFinite(value) && value >= 0 && value <= 1) video.volume = value
        video.muted = silent === true
      } catch { /* Keep the browser's volume. */ }
      changed()
      video.addEventListener('volumechange', changed)
      onCleanup(() => video.removeEventListener('volumechange', changed))
    }
    const availability = (event: Event) => setAirPlay((event as Event & { availability: string }).availability === 'available')
    video.addEventListener('webkitplaybacktargetavailabilitychanged', availability)
    onCleanup(() => video.removeEventListener('webkitplaybacktargetavailabilitychanged', availability))
  })
  const [reporting, setReporting] = createSignal(false)
  const [shown, setShown] = createSignal(true)
  const [panel, setPanel] = createSignal<Panel>()
  const [closed, setClosed] = createSignal(false)
  const phase = () => playback.upNext().phase
  const cardOpen = () => phase() !== 'hidden' && !closed() && !panel()
  createEffect(() => {
    const busy = Boolean(panel() || reporting())
    untrack(() => playback.pauseOffer(busy))
  })
  createEffect(() => {
    if (phase() === 'hidden') setClosed(false)
  })
  const [speed, setSpeed] = createSignal<number>()
  const [stage, setStage] = createSignal({ height: 0, middleEndsAt: 0 })
  let middle!: HTMLDivElement
  let hiding: ReturnType<typeof setTimeout> | undefined

  /** Shows the controls, and hides them again once the film is left to play. */
  const wake = (): void => {
    setShown(true)
    clearTimeout(hiding)
    hiding = setTimeout(() => {
      const busy = playback.status() !== 'playing' || panel() || props.root.querySelector('.chrome :focus-visible, .scrub-preview')
      if (!busy) setShown(false)
    }, HIDE_MS)
  }
  createEffect(() => {
    if (playback.status() === 'ended') setPanel(undefined)
    panel()
    wake()
  })
  createEffect(() => (props.root.dataset['chrome'] = String(shown())))
  createEffect(() => {
    const title = playback.title()
    if (title) document.title = title
  })
  onCleanup(() => {
    clearTimeout(hiding)
    delete props.root.dataset['chrome']
  })

  const seekBy = (ms: number): void => playback.seek(playback.positionMs() + ms)
  const onKey = (event: KeyboardEvent): void => {
    const target = event.target as HTMLElement
    if (reporting() || event.metaKey || event.ctrlKey || event.altKey) return
    if (event.key === 'Escape') {
      playback.interact()
      if (panel()) setPanel(undefined)
      else if (cardOpen() && phase() !== 'dismissed') {
        event.preventDefault()
        if (playback.lease()?.nextEpisode) playback.dismiss()
        else setClosed(true)
      } else if (!document.fullscreenElement) leaveWatching()
      return
    }
    if (volumeControl && !target.closest('input:not(.volume), select, textarea')) {
      const key = event.key.toLowerCase()
      if (key === 'm' || key === 'arrowup' || key === 'arrowdown') {
        event.preventDefault()
        if (key === 'm') toggleMute()
        else volume(video.volume + (key === 'arrowup' ? 0.1 : -0.1))
        return wake()
      }
    }
    // Leave the keys of a focused button or slider to that control.
    if (target.closest('button, input')) return wake()
    const action = {
      ' ': playback.togglePlay, k: playback.togglePlay, f: playback.toggleFullScreen,
      ArrowLeft: () => seekBy(-GESTURES.seekMs), ArrowRight: () => seekBy(GESTURES.seekMs),
    }[event.key]
    if (!action) return
    event.preventDefault()
    action()
    wake()
  }
  onMount(() => {
    props.root.addEventListener('click', playback.interact)
    props.root.addEventListener('pointerdown', playback.interact)
    props.root.addEventListener('change', playback.interact)
    onCleanup(() => {
      props.root.removeEventListener('click', playback.interact)
      props.root.removeEventListener('pointerdown', playback.interact)
      props.root.removeEventListener('change', playback.interact)
    })
    addEventListener('keydown', onKey)
    onCleanup(() => removeEventListener('keydown', onKey))
  })

  /**
   * A phone gives a tap that is only near a button to that button, so keeping
   * the buttons away from the edges is not enough. The place it reports is true.
   */
  onMount(() => {
    const outside = (x: number): boolean => x <= EDGE_PX || x >= innerWidth - EDGE_PX
    const onPicture = (event: Event): boolean => (event.target as Element).matches('.surface')
    const onDown = (event: PointerEvent): void => {
      if (event.pointerType === 'touch' && outside(event.clientX) && !onPicture(event)) event.stopPropagation()
    }
    // Without its default a touch never becomes a click.
    const onTouch = (event: TouchEvent): void => {
      if (onPicture(event) || outside(event.changedTouches[0]?.clientX ?? 0)) event.preventDefault()
    }
    props.root.addEventListener('pointerdown', onDown, { capture: true })
    props.root.addEventListener('touchstart', onTouch, { capture: true, passive: false })
    onCleanup(() => {
      props.root.removeEventListener('pointerdown', onDown, { capture: true })
      props.root.removeEventListener('touchstart', onTouch, { capture: true })
    })
  })

  const failed = () => playback.status() === 'failed'
  const [spinning, setSpinning] = createSignal(playback.status() === 'loading')
  createEffect(() => {
    if (!playback.waiting() || failed()) return void setSpinning(false)
    const showing = setTimeout(() => setSpinning(true), playback.status() === 'loading' ? 0 : SPINNER_AFTER_MS)
    onCleanup(() => clearTimeout(showing))
  })

  onMount(() => {
    let frame = 0
    const measure = (): void => {
      const { top } = props.root.getBoundingClientRect()
      const button = middle.querySelector('.big') as HTMLElement
      setStage({ height: props.root.clientHeight, middleEndsAt: button.getBoundingClientRect().bottom - top })
    }
    const observer = new ResizeObserver(() => {
      if (!frame) frame = requestAnimationFrame(() => ((frame = 0), measure()))
    })
    observer.observe(props.root)
    observer.observe(middle)
    onCleanup(() => (cancelAnimationFrame(frame), observer.disconnect()))
  })
  /** Captions stay between the buttons in the middle and the bar at the bottom. */
  const room = () => captionRoom({
    picture: playback.picture(), stageHeight: stage().height, controlsShown: shown(), middleEndsAt: stage().middleEndsAt,
  })

  const toggleControls = (): void => {
    if (panel()) return void setPanel(undefined)
    if (shown()) setShown(false)
    else wake()
  }

  return (
    <>
      <Surface playback={playback} toggleControls={toggleControls} seekBy={seekBy} setSpeed={setSpeed} wake={wake} />
      <Show when={spinning()}>
        <div class="spinner" role="status" aria-label="Loading" />
      </Show>
      <Show when={speed()}>{(rate) => <p class="speed">{rate()}x</p>}</Show>

      <div class="chrome" data-shown={shown()} onPointerMove={wake} onFocusIn={wake}>
        <div class="chrome-top">
          <button class="icon" type="button" aria-label="Back" onClick={leaveWatching}><icons.Back /></button>
          <h1>{playback.title()}</h1>
          <Show when={playback.lease()}>{(current) => <VideoProblem lease={current()} video={video} onOpen={setReporting} />}</Show>
        </div>
        <div class="chrome-middle" ref={middle} data-hidden={spinning() || failed()}>
          <button class="icon" type="button" aria-label="Back 10 seconds" onClick={() => seekBy(-GESTURES.seekMs)}><icons.Rewind /></button>
          <button class="icon big" type="button" aria-label={{ playing: 'Pause', ended: 'Play again' }[playback.status() as string] ?? 'Play'} onClick={playback.togglePlay}>
            <Show when={playback.status() === 'playing'} fallback={<icons.Play />}><icons.Pause /></Show>
          </button>
          <button class="icon" type="button" aria-label="Forward 10 seconds" onClick={() => seekBy(GESTURES.seekMs)}><icons.Forward /></button>
        </div>
        <div class="chrome-bottom">
          <Scrub playback={playback} wake={wake} />
          <div class="chrome-bar">
            <span class="time">{clock(playback.positionMs())} / {clock(playback.durationMs())}</span>
            <Show when={volumeControl}>
              <button class="icon sound" type="button" aria-label={muted() ? 'Unmute' : 'Mute'} onClick={toggleMute}>
                <Show when={muted()} fallback={<icons.Volume />}><icons.Muted /></Show>
              </button>
              <input class="range volume" type="range" min="0" max="100" step="1" value={muted() ? 0 : Math.round(level() * 100)} aria-label="Volume" onInput={(event) => volume(event.currentTarget.valueAsNumber / 100)} />
            </Show>
            <Show when={picker && airPlay()}><button class="icon" type="button" aria-label="AirPlay" onClick={() => picker?.call(video)}><icons.AirPlay /></button></Show>
            <button class="icon" type="button" aria-label="Subtitles and sound" aria-expanded={panel() === 'subtitles'} onClick={() => setPanel(panel() === 'subtitles' ? undefined : 'subtitles')}><icons.Captions /></button>
            <button class="icon" type="button" aria-label="Quality" aria-expanded={panel() === 'quality'} onClick={() => setPanel(panel() === 'quality' ? undefined : 'quality')}><icons.Quality /></button>
            <Show when={playback.canFullScreen()}>
              <button class="icon" type="button" aria-label="Full screen" onClick={() => void playback.toggleFullScreen()}><icons.Expand /></button>
            </Show>
          </div>
        </div>
      </div>

      <div
        class="picture"
        style={{
          '--picture-x': `${playback.picture().x}px`, '--picture-y': `${playback.picture().y}px`,
          '--picture-w': `${playback.picture().width}px`, '--picture-h': `${playback.picture().height}px`,
          '--above': `${room().above}px`, '--below': `${room().below}px`,
        }}
      >
        <SubtitleStage cues={playback.cues()} height={playback.picture().height} place="over-picture" />
      </div>

      <Show when={cardOpen() && !failed()}>
        <UpNextCard playback={playback} />
      </Show>
      <Show when={playback.tapToPlay() && !failed()}>
        <div class="notice">
          <button class="button primary" type="button" onClick={() => void playback.play()}><icons.Play /> Tap to play {playback.tapToPlay()}</button>
          <button class="button" type="button" onClick={leaveWatching}>Go back</button>
        </div>
      </Show>
      <Show when={!cardOpen() && !panel() && !failed() && playback.status() !== 'ended' && playback.skip()}>
        {(skip) => <button class="button skip" type="button" onClick={() => playback.seek(skip().toMs)}>{skip().label}</button>}
      </Show>
      <Show when={panel() === 'subtitles' && !failed()}><SubtitlePanel playback={playback} /></Show>
      <Show when={panel() === 'quality' && !failed()}><QualityPanel playback={playback} /></Show>
      <Show when={failed()}>
        <div class="notice" role="alert">
          <p>{playback.failure()}</p>
          <div class="buttons">
            <button class="button primary" type="button" onClick={playback.retry}>Play again</button>
            <button class="button" type="button" onClick={leaveWatching}>Go back</button>
          </div>
          <OtherPlayer />
        </div>
      </Show>
    </>
  )
}

function UpNextCard(props: { playback: Playback }): JSX.Element {
  const { playback } = props
  const state = playback.upNext
  const gap = () => playback.lease()?.nextEpisodeGap
  const finale = () => playback.lease()?.finale
  const next = () => gap() || finale() ? undefined : playback.lease()?.nextEpisode
  const season = () => finale()?.nextSeason
  const guard = () => state().phase === 'binge-guard'
  const ended = () => playback.status() === 'ended'
  const number = () => next() ?? gap()
  const name = createMemo(() => {
    const at = number()
    if (at) return [labelOf(at), at.title].filter(Boolean).join(' · ')
    return finale()?.kind === 'series' ? 'Series complete' : `Season ${finale()?.completedSeason} complete`
  })
  const [announcement, setAnnouncement] = createSignal('')
  onMount(() => setAnnouncement(`${guard() ? 'Still watching? ' : ''}${name()}`))
  const eyebrow = () => {
    if (guard()) return 'Still watching?'
    const premiere = next()?.episodeNumber === 1
    const left = state().remainingMs
    if (left) return `${premiere ? 'Next season · ' : ''}Next in ${Math.ceil(left / 1000)}s`
    return premiere ? 'Next season' : 'Next episode'
  }
  const advance = () => {
    const episode = next()
    if (episode) void playback.advanceTo(episode.itemId, { handsFree: false })
  }
  const backToShow = () => {
    const tmdbId = gap()?.tmdbId ?? finale()?.tmdbId
    const itemId = gap()?.seriesId
    if (!tmdbId && !itemId) return leaveWatching()
    const path = pathTo(routeOf({ mediaType: 'tv', itemId: itemId ?? null, tmdbId: tmdbId ?? null }))
    if (path === pathTo(route())) leaveWatching()
    else land(path)
  }
  const [request, setRequest] = createSignal<'sending' | 'sent'>()
  const [error, setError] = createSignal('')
  const getSeason = async () => {
    setRequest('sending')
    setError('')
    try {
      await call('POST', '/requests', { mediaType: 'tv', tmdbId: finale()?.tmdbId, seasons: [season()?.seasonNumber] })
      setRequest('sent')
      refreshTitles()
    } catch (reason) {
      setRequest(undefined)
      setError(messageOf(reason))
    }
  }
  const status = () => {
    const later = season()
    if (gap()) return gap()?.phase === 'acquiring' ? 'On its way, not ready yet' : 'Not ready yet'
    if (!later) return
    if (later.phase === 'acquiring' || request() === 'sent') return `Season ${later.seasonNumber} is on its way`
    if (later.phase === 'upcoming' && later.airDate) return `Season ${later.seasonNumber} starts ${dayWords(later.airDate, today())}`
    return error()
  }
  const fill = () => share((state().totalMs ?? 0) - (state().remainingMs ?? 0), state().totalMs ?? 0)
  return (
    <Show when={state().phase !== 'dismissed'} fallback={
      <Show when={next()}>{(at) => <button type="button" class="button skip next-pill" onClick={advance}>Next: {labelOf(at())}</button>}</Show>
    }>
      <section class="up-next" aria-label={name()}>
        <span class="visually-hidden" aria-live="polite">{announcement()}</span>
        <Show when={next()} fallback={
          <>
            <h2>{name()}</h2>
            <Show when={status()}>{(words) => <p role="status">{words()}</p>}</Show>
            <div class="next-actions">
              <Show when={season()?.phase === 'requestable' && finale()?.tmdbId && capabilities()?.requests.available && request() !== 'sent'}>
                <button type="button" class="button primary" disabled={Boolean(request())} onClick={getSeason}>Get Season {season()?.seasonNumber}</button>
              </Show>
              <button class="button" type="button" onClick={backToShow}>Back to show</button>
            </div>
          </>
        }>
          {(episode) => (
            <>
              <div class="next-info">
                <div class="wide"><Art src={episode().stillUrl} name={episode().title} words={false} eager /></div>
                <div>
                  <p>{eyebrow()}</p>
                  <h2 title={name()}>{name()}</h2>
                </div>
              </div>
              <div class="next-actions">
                <button class="button primary" type="button" onClick={advance} style={{ '--fill': fill() }}>
                  <Show when={!guard()}><icons.Play /></Show>{guard() ? 'Continue watching' : 'Play next'}
                </button>
                <button class="button" type="button" onClick={() => guard() ? leaveWatching() : playback.dismiss()}>
                  {guard() ? 'Done for now' : ended() ? 'Stay here' : 'Watch credits'}
                </button>
              </div>
            </>
          )}
        </Show>
      </section>
    </Show>
  )
}

/** Turns touches into what the interaction contract says they mean. */
function Surface(props: {
  playback: Playback
  toggleControls: () => void
  seekBy: (ms: number) => void
  setSpeed: (rate: number | undefined) => void
  wake: () => void
}): JSX.Element {
  let state: GestureState = GESTURE_IDLE
  let holding: ReturnType<typeof setTimeout> | undefined
  let finger: number | undefined

  const send = (event: GestureEvent): void => {
    const step = stepGesture(state, event, performance.now())
    state = step.state
    if (!state.press) clearTimeout(holding)
    for (const action of step.actions) {
      if (action.type === 'toggle-controls') props.toggleControls()
      else if (action.type === 'seek') props.seekBy(action.byMs)
      else {
        const rate = action.type === 'hold-start' ? action.rate : undefined
        props.playback.holdSpeed(rate)
        props.setSpeed(rate)
      }
    }
  }
  onCleanup(() => send({ type: 'cancel' }))

  return (
    <div
      class="surface"
      onContextMenu={(event) => event.preventDefault()}
      onPointerDown={(event) => {
        if (event.button !== 0 || finger !== undefined) return
        finger = event.pointerId
        const box = event.currentTarget.getBoundingClientRect()
        event.currentTarget.setPointerCapture(event.pointerId)
        send({ type: 'down', x: event.clientX - box.left, y: event.clientY - box.top, width: box.width })
        clearTimeout(holding)
        // A timer can fire a hair early. The contract counts whole time passed.
        holding = setTimeout(() => send({ type: 'timer' }), GESTURES.holdMs + 2)
      }}
      onPointerMove={(event) => {
        const box = event.currentTarget.getBoundingClientRect()
        if (event.pointerId === finger) send({ type: 'move', x: event.clientX - box.left, y: event.clientY - box.top })
        else if (event.pointerType === 'mouse') props.wake()
      }}
      onPointerUp={(event) => {
        if (event.pointerId !== finger) return
        finger = undefined
        send({ type: 'up', width: event.currentTarget.clientWidth })
      }}
      onPointerCancel={(event) => {
        if (event.pointerId !== finger) return
        finger = undefined
        send({ type: 'cancel' })
      }}
    />
  )
}

function Scrub(props: { playback: Playback; wake: () => void }): JSX.Element {
  const { playback } = props
  const [dragging, setDragging] = createSignal<number>()
  const [hovering, setHovering] = createSignal<number>()
  let input!: HTMLInputElement
  let finger: number | undefined
  const at = () => dragging() ?? playback.positionMs()
  const preview = createMemo(() => {
    const ms = dragging() ?? hovering()
    if (ms === undefined) return undefined
    // The pictures' addresses end with the stream. The time is worth showing without one.
    const sheet = playback.status() === 'ended' ? undefined : playback.lease()?.trickplay
    const frame = sheet ? trickplayFrame(sheet, ms) : undefined
    return { ms, picture: sheet && frame ? { sheet, frame } : undefined }
  })

  const msAt = (event: PointerEvent): number => {
    const box = input.getBoundingClientRect()
    return Math.min(1, Math.max(0, (event.clientX - box.left) / box.width)) * playback.durationMs()
  }
  const forget = (): void => void setHovering(undefined)
  /** Where the pointer was before the drag says nothing about where it is after it. */
  const letGo = (): void => {
    finger = undefined
    batch(() => {
      forget()
      setDragging(undefined)
    })
    props.wake()
  }
  onMount(() => {
    // The browser's own slider is left to the keyboard and to screen readers. On
    // a phone it moves its thumb for a tap and never says that the tap ended.
    const mine = (event: Event): void => event.preventDefault()
    input.addEventListener('touchstart', mine, { passive: false })
    input.addEventListener('mousedown', mine)
    input.addEventListener('touchend', forget)
    input.addEventListener('touchcancel', forget)
    addEventListener('blur', letGo)
    onCleanup(() => removeEventListener('blur', letGo))
  })
  return (
    <div class="scrub">
      <Show when={preview()}>
        {(shot) => (
          <div class="scrub-preview" style={{ '--at': share(shot().ms, playback.durationMs()), '--w': `${shot().picture?.sheet.width ?? 64}px`, '--h': `${shot().picture?.sheet.height ?? 0}px` }}>
            <Show when={shot().picture}>
              {(picture) => (
                <div
                  style={{
                    'background-image': `url("${picture().frame.url}")`,
                    'background-position': `-${picture().frame.x}px -${picture().frame.y}px`,
                    'background-size': `${picture().sheet.width * picture().sheet.columns}px ${picture().sheet.height * picture().sheet.rows}px`,
                  }}
                />
              )}
            </Show>
            {clock(shot().ms)}
          </div>
        )}
      </Show>
      <div class="track" style={{ '--played': share(at(), playback.durationMs()), '--buffered': share(playback.bufferedMs(), playback.durationMs()) }}>
        <span class="buffered" />
        <span class="played" />
      </div>
      <input
        ref={input}
        type="range" min="0" step="1000" aria-label="Position"
        max={playback.durationMs()} value={at()} aria-valuetext={`${clock(at())} of ${clock(playback.durationMs())}`}
        onInput={(event) => {
          playback.seek(event.currentTarget.valueAsNumber)
          props.wake()
        }}
        onPointerDown={(event) => {
          if (event.button !== 0 || finger !== undefined) return
          finger = event.pointerId
          // Followed from here on even when the finger leaves the bar.
          input.setPointerCapture(event.pointerId)
          batch(() => {
            forget()
            setDragging(msAt(event))
          })
          props.wake()
        }}
        onPointerMove={(event) => {
          if (event.pointerId === finger) {
            setDragging(msAt(event))
            props.wake()
          } else if (event.pointerType === 'mouse') setHovering(msAt(event))
        }}
        onPointerUp={(event) => {
          if (event.pointerId !== finger) return
          playback.seek(msAt(event))
          letGo()
        }}
        onPointerCancel={(event) => event.pointerId === finger && letGo()}
        onLostPointerCapture={(event) => event.pointerId === finger && letGo()}
        onPointerLeave={forget}
        onBlur={letGo}
      />
    </div>
  )
}

function Options<T>(props: {
  legend: string
  name: string
  options: { value: T; label: string }[]
  chosen: (value: T) => boolean
  choose: (value: T) => void
  /** Puts short names next to each other. */
  sideBySide?: boolean
  /** Keeps a long list to a few rows that scroll by themselves. */
  short?: boolean
}): JSX.Element {
  let list!: HTMLDivElement
  onMount(() => {
    // Also when the list gives up rows to what appears under it.
    const observer = new ResizeObserver(() => {
      const chosen = list.querySelector<HTMLElement>('label:has(:checked)')
      if (chosen) list.scrollTop = chosen.offsetTop - (list.clientHeight - chosen.offsetHeight) / 2
    })
    observer.observe(list)
    onCleanup(() => observer.disconnect())
  })
  return (
    <fieldset class="choices">
      <legend>{props.legend}</legend>
      <div class="options" ref={list} classList={{ 'side-by-side': props.sideBySide === true, short: props.short === true }}>
        <For each={props.options}>
          {(option) => (
            <label>
              <input type="radio" name={props.name} checked={props.chosen(option.value)} onChange={() => props.choose(option.value)} />
              <span>{option.label}</span>
            </label>
          )}
        </For>
      </div>
    </fieldset>
  )
}

const LOOKS = [['styled', 'Styled'], ['plain', 'Plain']] as const

function SubtitlePanel(props: { playback: Playback }): JSX.Element {
  const lease = () => props.playback.lease()
  const subtitle = () => props.playback.subtitle()
  const hasLooks = () => subtitle()?.kind === 'styled' && Boolean(subtitle()?.captionsUrl)
  const subtitles = createMemo(() => [
    { value: undefined, label: 'Off' },
    ...(lease()?.subtitles ?? []).map((track) => ({ value: track, label: track.label })),
  ])
  const audio = createMemo(() => (lease()?.audio ?? []).map((track) => ({ value: track.index, label: track.label })))
  return (
    <div class="panel" role="group" aria-label="Subtitles and sound">
      <Options
        legend="Subtitles" name="subtitle-track" options={subtitles()} short
        chosen={(track) => track?.index === subtitle()?.index}
        choose={props.playback.setSubtitles}
      />
      <Show when={hasLooks()}>
        <Segments legend="Look" name="subtitle-look" options={LOOKS} value={props.playback.plain() ? 'plain' : 'styled'} onChange={(look) => props.playback.setPlainSubtitles(look === 'plain')} />
      </Show>
      <Show when={subtitle()?.kind === 'text' || (hasLooks() && props.playback.plain())}><SubtitleControls name="player" /></Show>
      <Show when={audio().length > 1}>
        <Options
          legend="Sound" name="audio-track" options={audio()} sideBySide
          chosen={(index) => Boolean(lease()?.audio.find((track) => track.index === index)?.selected)}
          choose={props.playback.setAudio}
        />
      </Show>
    </div>
  )
}

function QualityPanel(props: { playback: Playback }): JSX.Element {
  const options = createMemo((): { value: Quality; label: string }[] => {
    const bitrate = props.playback.quality() === 'auto' ? props.playback.bitrate() : undefined
    return [
      { value: 'auto', label: bitrate ? `Auto, now ${pictureTier(bitrate)}` : 'Auto' },
      { value: 'best', label: 'Best' },
      { value: 'save-data', label: 'Save data' },
    ]
  })
  return (
    <div class="panel" role="group" aria-label="Quality">
      <Options legend="Quality" name="quality" options={options()} chosen={(value) => value === props.playback.quality()} choose={props.playback.setQuality} />
      <OtherPlayer />
    </div>
  )
}
