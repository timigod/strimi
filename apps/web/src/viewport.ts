import { shellLayout } from '@strimi/core/interaction-contract'
import { createSignal } from 'solid-js'

const [keyboardOpen, setKeyboardOpen] = createSignal(false)
export { keyboardOpen }

/** Keeps the shell exactly as tall as the part of the page that can be seen. */
export function followViewport(): void {
  const visible = window.visualViewport
  if (!visible) return
  const update = (): void => {
    const layout = shellLayout({ innerHeight, visibleHeight: visible.height, scale: visible.scale })
    // Fill the fixed body edge-to-edge when no keyboard is open so iOS standalone
    // PWAs never stop short of the bottom safe area due to WebKit's 100dvh bug.
    const height = layout.keyboard ? `${layout.height}px` : '100%'
    const keyboardBottom = layout.keyboard ? Math.max(0, Math.round(innerHeight - layout.height - visible.offsetTop)) : 0
    document.documentElement.style.setProperty('--app-h', height)
    document.documentElement.style.setProperty('--kb-bottom', `${keyboardBottom}px`)
    setKeyboardOpen(layout.keyboard)
    document.documentElement.style.setProperty('--vv-top', `${layout.keyboard ? visible.offsetTop : 0}px`)
  }
  visible.addEventListener('resize', update)
  visible.addEventListener('scroll', update)
  update()
}
