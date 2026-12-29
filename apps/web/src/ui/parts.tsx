import { For, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { wayOut } from '../router.ts'

export function clock(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000))
  const [h, m, s] = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60]
  const tail = `${h ? String(m).padStart(2, '0') : m}:${String(s).padStart(2, '0')}`
  return h ? `${h}:${tail}` : tail
}

export const share = (part: number, whole: number): string =>
  `${whole > 0 ? Math.min(100, Math.max(0, (part / whole) * 100)) : 0}%`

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
