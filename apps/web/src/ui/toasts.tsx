import { TOASTS } from '@strimi/core/interaction-contract'
import { createSignal, For } from 'solid-js'
import type { JSX } from 'solid-js'

const [toasts, setToasts] = createSignal<{ text: string }[]>([])
let viewport: HTMLDivElement | undefined

export function toast(text: string): void {
  const entry = { text }
  setToasts((shown) => [...shown.slice(1 - TOASTS.atOnce), entry])
  raiseToasts()
  setTimeout(() => {
    setToasts((shown) => shown.filter((one) => one !== entry))
    if (toasts().length === 0 && viewport?.matches(':popover-open')) viewport.hidePopover()
  }, TOASTS.visibleMs)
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
      <For each={toasts()}>{(entry) => <p class="toast">{entry.text}</p>}</For>
    </div>
  )
}
