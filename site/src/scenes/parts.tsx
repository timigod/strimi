import type { ComponentChildren, JSX } from 'preact'
import { useEffect, useRef, useState } from 'preact/hooks'
import { POSTER } from './titles.ts'
import type { Title } from './titles.ts'

const PATHS = {
  home: <path d="M4 10.5 12 4l8 6.5V19a1 1 0 0 1-1 1h-4.5v-5.5h-5V20H5a1 1 0 0 1-1-1z" />,
  browse: <><circle cx="11" cy="11" r="6.5" /><path d="m16 16 4.5 4.5" /></>,
  library: <><path d="M5 4.5v15M10 4.5v15" /><path d="m14.2 5.3 4.6 13.8" /></>,
  connect: <><rect x="3" y="5" width="18" height="12" rx="2" /><path d="M8.5 20.5h7" /></>,
  you: <><circle cx="12" cy="8.2" r="3.7" /><path d="M4.8 20a7.3 7.3 0 0 1 14.4 0" /></>,
  key: <><circle cx="8" cy="8" r="4.8" /><path d="m11.5 11.5 9 9M17 17l2.6-2.6" /></>,
  back: <path d="m14.5 5-7 7 7 7" />,
  next: <path d="m9.5 5 7 7-7 7" />,
  play: <path d="M8 5.2v13.6L19 12z" fill="currentColor" />,
  pause: <path d="M8.5 5.5v13M15.5 5.5v13" stroke-width="3.4" />,
  captions: <><rect x="3" y="5" width="18" height="14" rx="2.4" /><path d="M7 11.5h4M14 11.5h3M7 15h2.5M12.5 15H17" /></>,
  expand: <path d="M4 9V4.5h4.5M15.5 4.5H20V9M20 15v4.5h-4.5M8.5 19.5H4V15" />,
  check: <path d="m5 12.5 4.6 4.7L19 7.5" stroke-width="2.4" />,
  plus: <path d="M12 5v14M5 12h14" />,
  diary: <><path d="M6 3.5h11.5a1 1 0 0 1 1 1v15a1 1 0 0 1-1 1H6z" /><path d="M9 3.5v17M12.3 8.5h3M12.3 12h3" /></>,
  bin: <path d="M5 7h14M9.5 7V4.5h5V7M7 7l.8 12.5h8.4L17 7M10.5 10.5v5.5M13.5 10.5v5.5" />,
  again: <><path d="M19 12a7 7 0 1 1-2-4.9" /><path d="M17.4 3.4v4h-4" /></>,
  heart: <path d="M12 19.5S4 14.8 4 9.3A4.2 4.2 0 0 1 12 7.4a4.2 4.2 0 0 1 8 1.9c0 5.5-8 10.2-8 10.2z" />,
  pin: <path d="M9 4h6l-.8 6.2 3.3 3.3h-11l3.3-3.3zM12 13.5V20" />,
  phone: <><rect x="7" y="3" width="10" height="18" rx="2.2" /><path d="M11 18h2" /></>,
  laptop: <><rect x="4.5" y="5" width="15" height="10.5" rx="1.5" /><path d="M2.5 19h19" /></>,
  box: <><rect x="4" y="8" width="16" height="9" rx="2.5" /><path d="M16.5 12.5v.01" stroke-width="2.4" /></>,
  stick: <><rect x="2.5" y="8.5" width="14" height="7" rx="2" /><path d="M16.5 10.2h4.5v3.6h-4.5" /></>,
  console: <path d="M8 7h8a5 5 0 0 1 5 5v3a2.5 2.5 0 0 1-4.6 1.3L15 14.5H9l-1.4 1.8A2.5 2.5 0 0 1 3 15v-3a5 5 0 0 1 5-5zM8.5 9.6v2.8M7.1 11h2.8M15.5 11v.01" />,
  film: <><rect x="3.5" y="5" width="17" height="14" rx="2" /><path d="m10.3 9.3 4.4 2.7-4.4 2.7z" fill="currentColor" /></>,
  lock: <><rect x="5" y="10.5" width="14" height="9.5" rx="2.2" /><path d="M8.2 10.5V8a3.8 3.8 0 0 1 7.6 0v2.5" /></>,
  sun: <><circle cx="12" cy="12" r="4" /><path d="M12 3v2M12 19v2M3 12h2M19 12h2M5.6 5.6 7 7M17 17l1.4 1.4M18.4 5.6 17 7M7 17l-1.4 1.4" /></>,
  moon: <path d="M19.5 14.2A8 8 0 0 1 9.8 4.5a8 8 0 1 0 9.7 9.7z" />,
} satisfies Record<string, JSX.Element>
export type IconName = keyof typeof PATHS

export const Icon = ({ name }: { name: IconName }) => (
  <svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    {PATHS[name]}
  </svg>
)

/** The S that a projector throws on the wall. */
export const Mark = () => (
  <svg class="mark" viewBox="112 80 288 352" fill="none" stroke="currentColor" stroke-width="56" stroke-linecap="round" aria-hidden="true">
    <path d="M354 153c-24-25-58-30-90-30-54 0-94 27-94 64 0 38 35 51 92 62 53 13 92 31 92 73 0 40-44 65-100 65-39 0-74-9-99-36" />
  </svg>
)

export const Wordmark = () => <><Mark />Strimi</>

/** Every picture here is part of a scene that has its own words, so none needs any. */
export const Picture = ({ src, eager }: { src: string; eager?: boolean }) => (
  <img src={src} alt="" decoding="async" loading={eager ? 'eager' : 'lazy'} draggable={false} />
)
export const Poster = ({ of, eager }: { of: Title; eager?: boolean }) => <span class="poster"><Picture src={POSTER[of]} eager={eager ?? false} /></span>

/** A few choices side by side, one of them on. */
export function Choice<T extends string>({ label, options, value, onChange, disabled = false }: {
  label: string
  options: readonly (readonly [T, string])[]
  value: T
  onChange: (value: T) => void
  disabled?: boolean
}) {
  return (
    <div class="choice" role="group" aria-label={label}>
      {options.map(([id, name]) => (
        <button key={id} type="button" aria-pressed={!disabled && value === id} disabled={disabled} onClick={() => onChange(id)}>{name}</button>
      ))}
    </div>
  )
}

const STILL = '(prefers-reduced-motion: reduce)'
export const wantsStill = (): boolean => matchMedia(STILL).matches

/** Whether enough of an element is on screen to be watched. */
export function useSeen<T extends Element>(share = 0.4) {
  const ref = useRef<T>(null)
  const [seen, setSeen] = useState(false)
  useEffect(() => {
    const element = ref.current
    if (!element) return
    const watcher = new IntersectionObserver(([entry]) => {
      // A scene taller than the screen counts by how much of the screen it fills.
      if (entry) setSeen(entry.intersectionRatio >= share || entry.intersectionRect.height >= innerHeight * share)
    }, { threshold: [0, 0.1, 0.2, 0.3, share, 0.6, 0.8] })
    watcher.observe(element)
    return () => watcher.disconnect()
  }, [])
  return [ref, seen] as const
}

/**
 * Lets a scene play its own steps once, when somebody has scrolled to it. The first press in it stops
 * that for good, and from then on it only does what it is told. With reduced motion it never starts.
 */
export function useStory(steps: readonly (readonly [wait: number, step: () => void])[], rewind: () => void) {
  const [ref, seen] = useSeen<HTMLDivElement>()
  const told = useRef<'waiting' | 'telling' | 'over'>('waiting')
  const timers = useRef<ReturnType<typeof setTimeout>[]>([])
  const stop = (): void => {
    told.current = 'over'
    timers.current.forEach(clearTimeout)
    timers.current = []
  }
  useEffect(() => {
    if (wantsStill()) told.current = 'over'
    else rewind()
    return () => timers.current.forEach(clearTimeout)
  }, [])
  useEffect(() => {
    if (!seen || told.current !== 'waiting') return
    told.current = 'telling'
    let at = 0
    timers.current = steps.map(([wait, step]) => setTimeout(step, (at += wait)))
  }, [seen])
  // A press can take its own button away. The keyboard then stays in the scene, and does not start over at the top of the page.
  const held = useRef(false)
  useEffect(() => {
    if (held.current && document.activeElement === document.body) ref.current?.focus({ preventScroll: true })
  })
  const bind = {
    ref, tabIndex: -1, onPointerDown: stop, onKeyDown: stop,
    onFocusIn: () => void (held.current = true),
    onFocusOut: (event: FocusEvent) => void (held.current = held.current && !event.relatedTarget),
  }
  return { seen, bind }
}

export const Phone = ({ children, label }: { children: ComponentChildren; label?: string }) => (
  <div class="phone dark-room" role={label ? 'group' : undefined} aria-label={label}>
    <div class="phone-screen">
      <div class="phone-top" aria-hidden="true"><span>9:41</span><i /><b /></div>
      {children}
    </div>
  </div>
)

const TABS: [IconName, string][] = [['home', 'Home'], ['browse', 'Browse'], ['library', 'Library'], ['connect', 'Connect'], ['you', 'You']]
export const TabBar = () => (
  <div class="tabbar" aria-hidden="true">{TABS.map(([icon, name], at) => <span key={name} data-on={at === 0 || undefined}><Icon name={icon} />{name}</span>)}</div>
)

export const Window = ({ on, children }: { on: string; children: ComponentChildren }) => (
  <div class="window dark-room">
    <div class="window-bar" aria-hidden="true">
      <span class="wordmark"><Wordmark /></span>
      {TABS.map(([, name]) => <span key={name} data-on={name === on || undefined}>{name}</span>)}
    </div>
    {children}
  </div>
)
