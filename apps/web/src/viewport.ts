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
    // Without a keyboard, the browser's own dvh is right in more cases than any
    // number read here, a Home Screen app on iOS above all.
    const height = layout.keyboard ? `${layout.height}px` : '100dvh'
    document.documentElement.style.setProperty('--app-h', height)
    setKeyboardOpen(layout.keyboard)
    // iOS pushes the whole page up to show an input. The shell already fits.
    if (layout.keyboard && (scrollY !== 0 || visible.offsetTop !== 0)) scrollTo(0, 0)
  }
  visible.addEventListener('resize', update)
  visible.addEventListener('scroll', update)
  update()
}
