import { TOASTS } from '@strimi/core/interaction-contract'
import { createSignal, For, Show } from 'solid-js'
import type { JSX } from 'solid-js'

interface Entry {
  text: string
  /** One thing to do about it, such as taking it back. */
  action?: { label: string; run: () => void } | undefined
}

const [toasts, setToasts] = createSignal<Entry[]>([])
let viewport: HTMLDivElement | undefined

export function toast(text: string, action?: Entry['action']): void {
  const entry: Entry = { text, action }
  setToasts((shown) => [...shown.slice(1 - TOASTS.atOnce), entry])
  raiseToasts()
  setTimeout(() => remove(entry), action ? TOASTS.withActionMs : TOASTS.visibleMs)
}

function remove(entry: Entry): void {
  setToasts((shown) => shown.filter((one) => one !== entry))
  if (toasts().length === 0 && viewport?.matches(':popover-open')) viewport.hidePopover()
}

/**
 * The top layer stacks in the order things entered it, so entering again is
 * what puts toasts over a dialog. Call this after opening one.
 */
export function raiseToasts(): void {
  if (!viewport || toasts().length === 0) return
  if (viewport.matches(':popover-open')) viewport.hidePopover()
  viewport.showPopover()
}

export function ToastViewport(): JSX.Element {
  return (
    <div class="toasts" popover="manual" role="status" ref={(element) => (viewport = element)}>
      <For each={toasts()}>
        {(entry) => (
          <div class="toast">
            <span>{entry.text}</span>
            <Show when={entry.action}>
              {(action) => (
                <button type="button" onClick={() => { const { run } = action(); remove(entry); run() }}>{action().label}</button>
              )}
            </Show>
          </div>
        )}
      </For>
    </div>
  )
}
