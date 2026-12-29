import type { JSX } from 'solid-js'
import { Portal } from 'solid-js/web'
import { Close } from './icons.tsx'
import { raiseToasts } from './toasts.tsx'
import '../styles/dialog.css'

export interface DialogHandle {
  open: () => void
  close: () => void
}

/** On a phone it comes up from the bottom, where a thumb is. */
export function Dialog(props: { label: string; ref: (handle: DialogHandle) => void; onClose?: () => void; children: JSX.Element }): JSX.Element {
  let element!: HTMLDialogElement
  props.ref({
    open: () => {
      if (!element.open) element.showModal()
      // The browser picks the first button, which draws a ring round Close.
      if (document.activeElement?.ariaLabel === 'Close') element.focus()
      raiseToasts()
    },
    close: () => element.close(),
  })
  // Outside the page, so it has the theme's colours wherever it was opened.
  return (
    <Portal><dialog class="dialog" tabIndex={-1} aria-label={props.label} ref={element} onClose={() => props.onClose?.()} onClick={(event) => event.target === element && element.close()}>
      <div>
        <header>
          <h2>{props.label}</h2>
          <button class="round" type="button" aria-label="Close" onClick={() => element.close()}><Close /></button>
        </header>
        {props.children}
      </div>
    </dialog></Portal>
  )
}
