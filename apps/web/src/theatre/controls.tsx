import {
  BITRATES, GESTURE_IDLE, GESTURES, stepGesture, trickplayFrame,
} from '@strimi/core'
import type { GestureEvent, GestureState, Quality } from '@strimi/core'
import { createEffect, createMemo, createSignal, For, onCleanup, onMount, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { leaveWatching } from '../router.ts'
import * as icons from '../ui/icons.tsx'
import { clock, share } from '../ui/parts.tsx'
import { SubtitleControls, SubtitleStage } from '../ui/subtitles.tsx'
import type { Playback } from './playback.ts'

const HIDE_MS = 3_000
/** The height of the scrub bar and the buttons under it, with a little air. */
const CONTROLS_PX = 104
type Panel = 'subtitles' | 'quality'

export function Controls(props: { playback: Playback; root: HTMLElement }): JSX.Element {
  const { playback } = props
  const [shown, setShown] = createSignal(true)
  const [panel, setPanel] = createSignal<Panel>()
  const [speed, setSpeed] = createSignal<number>()
  let hiding: ReturnType<typeof setTimeout> | undefined

  /** Shows the controls, and hides them again once the film is left to play. */
  const wake = (): void => {
    setShown(true)
    clearTimeout(hiding)
    hiding = setTimeout(() => {
      const busy = playback.status() !== 'playing' || panel() || props.root.querySelector('.chrome :focus-visible')
      if (!busy) setShown(false)
    }, HIDE_MS)
  }
  createEffect(() => {
    playback.status()
    panel()
    wake()
  })
  createEffect(() => (props.root.dataset['chrome'] = String(shown())))
  createEffect(() => {
    const title = playback.lease()?.title
    if (title) document.title = title
  })
  onCleanup(() => {
    clearTimeout(hiding)
    delete props.root.dataset['chrome']
  })

  const seekBy = (ms: number): void => playback.seek(playback.positionMs() + ms)
  const onKey = (event: KeyboardEvent): void => {
    const target = event.target as HTMLElement
    if (event.metaKey || event.ctrlKey || event.altKey) return
    if (event.key === 'Escape') {
      if (panel()) setPanel(undefined)
      else if (!document.fullscreenElement) leaveWatching()
      return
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
    addEventListener('keydown', onKey)
    onCleanup(() => removeEventListener('keydown', onKey))
  })

  /** How far captions move up to stay clear of the controls under the picture. */
  const clear = (): number => {
    const { y, height } = playback.picture()
    return shown() ? Math.max(0, CONTROLS_PX - (playback.video.clientHeight - y - height)) : 0
  }

  const toggleControls = (): void => {
    if (panel()) return void setPanel(undefined)
    if (shown()) setShown(false)
    else wake()
  }

  return (
    <>
      <Surface playback={playback} toggleControls={toggleControls} seekBy={seekBy} setSpeed={setSpeed} wake={wake} />
      <Show when={playback.waiting() && playback.status() !== 'failed'}>
        <div class="spinner" role="status" aria-label="Loading" />
      </Show>
      <Show when={speed()}>{(rate) => <p class="speed">{rate()}x</p>}</Show>

      <div class="chrome" data-shown={shown()} onPointerMove={wake} onFocusIn={wake}>
        <div class="chrome-top">
          <button class="icon" type="button" aria-label="Back" onClick={leaveWatching}><icons.Back /></button>
          <h1>{playback.lease()?.title}</h1>
        </div>
        <div class="chrome-middle">
          <button class="icon" type="button" aria-label="Back 10 seconds" onClick={() => seekBy(-GESTURES.seekMs)}><icons.Rewind /></button>
          <button class="icon big" type="button" aria-label={playback.status() === 'playing' ? 'Pause' : 'Play'} onClick={playback.togglePlay}>
            <Show when={playback.status() === 'playing'} fallback={<icons.Play />}><icons.Pause /></Show>
          </button>
          <button class="icon" type="button" aria-label="Forward 10 seconds" onClick={() => seekBy(GESTURES.seekMs)}><icons.Forward /></button>
        </div>
        <div class="chrome-bottom">
          <Scrub playback={playback} wake={wake} />
          <div class="chrome-bar">
            <span class="time">{clock(playback.positionMs())} / {clock(playback.durationMs())}</span>
            <button class="icon" type="button" aria-label="Subtitles and sound" aria-expanded={panel() === 'subtitles'} onClick={() => setPanel(panel() === 'subtitles' ? undefined : 'subtitles')}><icons.Captions /></button>
            <button class="icon" type="button" aria-label="Quality" aria-expanded={panel() === 'quality'} onClick={() => setPanel(panel() === 'quality' ? undefined : 'quality')}><icons.Quality /></button>
            <button class="icon" type="button" aria-label="Full screen" onClick={playback.toggleFullScreen}><icons.Expand /></button>
          </div>
        </div>
      </div>

      <div
        class="picture"
        style={{
          '--picture-x': `${playback.picture().x}px`, '--picture-y': `${playback.picture().y}px`,
          '--picture-w': `${playback.picture().width}px`, '--picture-h': `${playback.picture().height}px`,
          '--clear': `${clear()}px`,
        }}
      >
        <SubtitleStage cues={playback.cues()} height={playback.picture().height} place="over-picture" />
      </div>

      <Show when={!panel() && playback.skip()}>
        {(skip) => <button class="button skip" type="button" onClick={() => playback.seek(skip().toMs)}>{skip().label}</button>}
      </Show>
      <Show when={panel() === 'subtitles'}><SubtitlePanel playback={playback} /></Show>
      <Show when={panel() === 'quality'}><QualityPanel playback={playback} /></Show>
      <Show when={playback.status() === 'failed'}>
        <div class="notice" role="alert">
          <p>{playback.failure()}</p>
          <div class="buttons">
            <button class="button primary" type="button" onClick={playback.retry}>Play again</button>
            <button class="button" type="button" onClick={leaveWatching}>Go back</button>
          </div>
        </div>
      </Show>
    </>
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
  const at = () => dragging() ?? playback.positionMs()
  const preview = createMemo(() => {
    const ms = dragging() ?? hovering()
    const sheet = playback.lease()?.trickplay
    const frame = ms !== undefined && sheet ? trickplayFrame(sheet, ms) : undefined
    return ms !== undefined && sheet && frame ? { ms, sheet, frame } : undefined
  })
  return (
    <div class="scrub">
      <Show when={preview()}>
        {(shot) => (
          <div class="scrub-preview" style={{ '--at': share(shot().ms, playback.durationMs()), '--w': `${shot().sheet.width}px`, '--h': `${shot().sheet.height}px` }}>
            <div
              style={{
                'background-image': `url("${shot().frame.url}")`,
                'background-position': `-${shot().frame.x}px -${shot().frame.y}px`,
                'background-size': `${shot().sheet.width * shot().sheet.columns}px ${shot().sheet.height * shot().sheet.rows}px`,
              }}
            />
            {clock(shot().ms)}
          </div>
        )}
      </Show>
      <div class="track" style={{ '--played': share(at(), playback.durationMs()), '--buffered': share(playback.bufferedMs(), playback.durationMs()) }}>
        <span class="buffered" />
        <span class="played" />
      </div>
      <input
        type="range" min="0" step="1000" aria-label="Position"
        max={playback.durationMs()} value={at()} aria-valuetext={`${clock(at())} of ${clock(playback.durationMs())}`}
        onInput={(event) => {
          setDragging(event.currentTarget.valueAsNumber)
          props.wake()
        }}
        onChange={(event) => {
          playback.seek(event.currentTarget.valueAsNumber)
          setDragging(undefined)
        }}
        onPointerMove={(event) => {
          if (event.pointerType !== 'mouse') return
          const box = event.currentTarget.getBoundingClientRect()
          const part = Math.min(1, Math.max(0, (event.clientX - box.left) / box.width))
          setHovering(part * playback.durationMs())
        }}
        onPointerLeave={() => setHovering(undefined)}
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
}): JSX.Element {
  return (
    <fieldset class="choices">
      <legend>{props.legend}</legend>
      <div class="options">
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

function SubtitlePanel(props: { playback: Playback }): JSX.Element {
  const lease = () => props.playback.lease()
  const subtitles = createMemo(() => [
    { value: undefined, label: 'Off' },
    ...(lease()?.subtitles ?? []).map((track) => ({ value: track, label: track.label })),
  ])
  const audio = createMemo(() => (lease()?.audio ?? []).map((track) => ({ value: track.index, label: track.label })))
  return (
    <div class="panel" role="group" aria-label="Subtitles and sound">
      <Options
        legend="Subtitles" name="subtitle-track" options={subtitles()}
        chosen={(track) => track?.index === props.playback.subtitle()?.index}
        choose={(track) => void props.playback.showSubtitle(track)}
      />
      <Show when={props.playback.subtitle()?.kind === 'text'}><SubtitleControls name="player" /></Show>
      <Show when={audio().length > 1}>
        <Options
          legend="Sound" name="audio-track" options={audio()}
          chosen={(index) => Boolean(lease()?.audio.find((track) => track.index === index)?.selected)}
          choose={props.playback.setAudio}
        />
      </Show>
    </div>
  )
}

const rate = (bitrate: number): string => `${bitrate / 1_000_000} Mbps`

function QualityPanel(props: { playback: Playback }): JSX.Element {
  const options = createMemo(() => {
    const bitrate = props.playback.bitrate()
    const auto = props.playback.quality().mode === 'auto' && bitrate ? `Auto, now ${rate(bitrate)}` : 'Auto'
    const fixed = BITRATES.map((value) => ({ value: { mode: 'fixed', bitrate: value } as Quality, label: rate(value) }))
    return [
      { value: { mode: 'auto' } as Quality, label: auto },
      { value: { mode: 'original' } as Quality, label: 'Original' },
      ...fixed,
    ]
  })
  const same = (value: Quality): boolean => {
    const current = props.playback.quality()
    return value.mode === current.mode && (value.mode !== 'fixed' || value.bitrate === (current as typeof value).bitrate)
  }
  return (
    <div class="panel" role="group" aria-label="Quality">
      <Options legend="Quality" name="quality" options={options()} chosen={same} choose={props.playback.setQuality} />
    </div>
  )
}
