import { createEffect, createResource, createSignal, on, onCleanup, Show, untrack } from 'solid-js'
import type { Component, JSX } from 'solid-js'
import { leaveWatching, showPage, watching, wayOut } from '../router.ts'
import { user } from '../store.ts'
import { OtherPlayer } from '../ui/parts.tsx'
import type { Playback } from './playback.ts'

export interface TheatreElements {
  root: HTMLElement
  video: HTMLVideoElement
  canvas: HTMLCanvasElement
  track: HTMLTrackElement
}

/** The player's code arrives the first time something is watched. */
const loadPlayer = async (elements: TheatreElements) => {
  const [{ createPlayback }, { Controls }] = await Promise.all([import('./playback.ts'), import('./controls.tsx')])
  return { playback: createPlayback(elements), Controls: Controls as Component<{ playback: Playback; root: HTMLElement }> }
}

/**
 * Holds the one video and the one canvas for the life of the page. They sit
 * beside the shell and are never made again, so going to a film and back
 * leaves both the player and the page underneath as they were.
 */
export function TheatreHost(): JSX.Element {
  let root!: HTMLElement
  let video!: HTMLVideoElement
  let canvas!: HTMLCanvasElement
  let track!: HTMLTrackElement
  let openedFrom: Element | null = null
  const [wanted, setWanted] = createSignal(false)
  const [player, { refetch }] = createResource(wanted, () => loadPlayer({ root, video, canvas, track }))
  const itemId = () => (user() ? watching() : undefined)

  createEffect(
    on(watching, (id, before) => {
      if (id) document.querySelector<HTMLMetaElement>('meta[name="theme-color"]')!.content = '#000000'
      else if (before) window.strimiTheme.use(window.strimiTheme.saved())
      if (id && !before) {
        openedFrom = document.activeElement
        setWanted(true)
        // Still inside the tap that asked for this. Safari lets a video start
        // later without another tap only if it was touched during one, and the
        // stream can take longer to arrive than a tap is remembered for.
        video.load()
        root.focus({ preventScroll: true })
      } else if (!id && before && openedFrom instanceof HTMLElement) {
        // The shell stops being inert in this same update, just after this.
        const target = openedFrom
        queueMicrotask(() => target.focus({ preventScroll: true }))
      }
    }),
  )
  createEffect(() => {
    if (player.error) return
    const id = itemId()
    const playback = player()?.playback
    if (!playback || !id) return
    untrack(() => void playback.open(id))
    onCleanup(() => void playback.close(Boolean(itemId())))
  })

  return (
    <section class="theatre" aria-label="Player" tabindex="-1" ref={root} data-open={watching() !== undefined} inert={watching() === undefined}>
      <video ref={video} playsinline webkit-playsinline preload="auto" x-webkit-airplay="allow">
        <track ref={track} kind="subtitles" label="Subtitles" />
      </video>
      <canvas ref={canvas} hidden />
      <Show when={watching()}>
        <Show when={user() !== null && !player.error && player()} fallback={<Waiting failed={Boolean(player.error)} retry={() => void refetch()} />}>
          {(ready) => {
            const { Controls, playback } = ready()
            return <Controls playback={playback} root={root} />
          }}
        </Show>
      </Show>
    </section>
  )
}

/**
 * Somebody whom another program sent here has no code to sign in with, so only
 * the ways back to that program are offered. Signing in is for everybody else.
 */
function Waiting(props: { failed: boolean; retry: () => void }): JSX.Element {
  const back = () => wayOut('back', '/app') !== undefined
  const fallback = () => wayOut('fallback', '/watch') !== undefined
  return (
    <Show when={props.failed || user() === null} fallback={<div class="spinner" role="status" aria-label="Loading" />}>
      <div class="notice">
        <p>{props.failed ? 'The player did not load.' : 'Sign in to watch this.'}</p>
        <Show when={props.failed || back() || !fallback()}>
          <div class="buttons">
            <Show when={props.failed}>
              <button class="button primary" type="button" onClick={() => props.retry()}>Try again</button>
            </Show>
            <Show when={props.failed || back()}>
              <button class="button" classList={{ primary: !props.failed && !fallback() }} type="button" onClick={leaveWatching}>Go back</button>
            </Show>
            <Show when={!props.failed && !back() && !fallback()}>
              <button class="button" type="button" onClick={showPage}>Sign in</button>
            </Show>
          </div>
        </Show>
        <OtherPlayer />
      </div>
    </Show>
  )
}
