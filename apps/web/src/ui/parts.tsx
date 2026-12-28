import { For, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import type { Title } from '../api.ts'
import { watch, wayOut } from '../router.ts'
import { raiseToasts } from './toasts.tsx'

/** A colour that belongs to a title for good, made from its name. */
export function hueOf(name: string): number {
  let hash = 7
  for (const character of name) hash = (hash * 31 + (character.codePointAt(0) ?? 0)) % 9973
  return hash % 360
}

export function clock(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000))
  const [h, m, s] = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60]
  const tail = `${h ? String(m).padStart(2, '0') : m}:${String(s).padStart(2, '0')}`
  return h ? `${h}:${tail}` : tail
}

export const share = (part: number, whole: number): string =>
  `${whole > 0 ? Math.min(100, Math.max(0, (part / whole) * 100)) : 0}%`

export function TitleCard(props: { title: Title }): JSX.Element {
  return (
    <button class="title-card" type="button" onClick={() => watch(props.title.id)}>
      <div class="poster" style={{ '--hue': hueOf(props.title.title) }}>{props.title.title}</div>
      <span class="small dim">{props.title.year ?? 'Play'}</span>
    </button>
  )
}

export function Progress(props: { positionMs: number; durationMs: number }): JSX.Element {
  return (
    <div class="progress" aria-hidden="true">
      <span style={{ '--done': share(props.positionMs, props.durationMs) }} />
    </div>
  )
}

export function Segments<T extends string>(props: {
  legend: string
  name: string
  options: readonly (readonly [T, string])[]
  value: T
  onChange: (value: T) => void
  /** Short enough to share a row in the player. */
  half?: boolean
}): JSX.Element {
  return (
    <fieldset class="choices" classList={{ half: props.half === true }}>
      <legend>{props.legend}</legend>
      <div class="segments">
        <For each={props.options}>
          {([value, label]) => (
            <label>
              <input type="radio" name={props.name} value={value} checked={props.value === value} onChange={() => props.onChange(value)} />
              <span>{label}</span>
            </label>
          )}
        </For>
      </div>
    </fieldset>
  )
}

/** Only there when the program that opened this one has a player of its own. */
export function OtherPlayer(): JSX.Element {
  return <Show when={wayOut('fallback', '/watch')}>{(path) => <a class="link small" href={path()}>Switch to classic player</a>}</Show>
}

export interface DialogHandle {
  open: () => void
  close: () => void
}

export function Dialog(props: { label: string; ref: (handle: DialogHandle) => void; children: JSX.Element }): JSX.Element {
  let element!: HTMLDialogElement
  props.ref({
    open: () => {
      element.showModal()
      raiseToasts()
    },
    close: () => element.close(),
  })
  return (
    <dialog class="dialog" aria-label={props.label} ref={element} onClick={(event) => event.target === element && element.close()}>
      <div>{props.children}</div>
    </dialog>
  )
}
