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
  play: <path d="M8 5.2v13.6L19 12z" fill="currentColor" />,
  pause: <path d="M8.5 5.5v13M15.5 5.5v13" stroke-width="3.4" />,
  check: <path d="m5 12.5 4.6 4.7L19 7.5" stroke-width="2.4" />,
  plus: <path d="M12 5v14M5 12h14" />,
  again: <><path d="M19 12a7 7 0 1 1-2-4.9" /><path d="M17.4 3.4v4h-4" /></>,
  send: <><path d="M12 15V4M7.5 8.2 12 3.7l4.5 4.5" /><path d="M5 12.5v6a1.5 1.5 0 0 0 1.5 1.5h11a1.5 1.5 0 0 0 1.5-1.5v-6" /></>,
  sun: <><circle cx="12" cy="12" r="4" /><path d="M12 3v2M12 19v2M3 12h2M19 12h2M5.6 5.6 7 7M17 17l1.4 1.4M18.4 5.6 17 7M7 17l-1.4 1.4" /></>,
  moon: <path d="M19.5 14.2A8 8 0 0 1 9.8 4.5a8 8 0 1 0 9.7 9.7z" />,
} satisfies Record<string, JSX.Element>
export type IconName = keyof typeof PATHS

export const Icon = ({ name }: { name: IconName }) => (
  <svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    {PATHS[name]}
  </svg>
)

/** The aperture: two wings that open on the light. */
export const Mark = () => (
  <svg class="mark" viewBox="0 0 32 26" fill="currentColor" aria-hidden="true">
    <path d="M1 11.7V5.6C1 2.7 3 1 6 1h25c-4.7 2.8-13.5 4.9-26.2 7-2.5.4-3.8 1.5-3.8 3.7ZM1 14.3v6.1c0 2.9 2 4.6 5 4.6h25c-4.7-2.8-13.5-4.9-26.2-7-2.5-.4-3.8-1.5-3.8-3.7Z" />
  </svg>
)

/** Every picture here is part of a scene that has its own words, so none needs any. */
export const Picture = ({ src, eager }: { src: string; eager?: boolean }) => (
  <img src={src} alt="" decoding="async" loading={eager ? 'eager' : 'lazy'} draggable={false} />
)
export const Poster = ({ of, eager }: { of: Title; eager?: boolean }) => <span class="poster"><Picture src={POSTER[of]} eager={eager ?? false} /></span>

const STILL = '(prefers-reduced-motion: reduce)'
export const wantsStill = (): boolean => matchMedia(STILL).matches

/** Whether enough of an element is on screen to be watched. */
export function useSeen<T extends Element>(share = 0.4) {
  const ref = useRef<T>(null)
  const [seen, setSeen] = useState(false)
  useEffect(() => {
    const element = ref.current
    if (!element) return
    const watcher = new IntersectionObserver((entries) => {
      // A busy browser hands over several at once, oldest first. Only the last one is still true.
      const entry = entries.at(-1)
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

/** The top of a phone screen: the time, and what the maker cut out of the glass. */
export const PhoneTop = () => <div class="phone-top" aria-hidden="true"><span>9:41</span><i /><b /></div>

/** `dark` is a screen that is a dark room whatever the page is: the way in, and the player. */
export const Phone = ({ children, label, dark }: { children: ComponentChildren; label: string; dark?: boolean }) => (
  <div class="phone" role="group" aria-label={label}>
    <div class={`phone-screen${dark ? ' dark-room' : ''}`}>
      <PhoneTop />
      {children}
    </div>
  </div>
)

const TABS: [IconName, string][] = [['home', 'Home'], ['browse', 'Browse'], ['library', 'Library'], ['connect', 'Connect'], ['you', 'You']]
export const TAB_NAMES = TABS.map(([, name]) => name)
export const TabBar = ({ on }: { on: string }) => (
  <div class="tabbar" aria-hidden="true">{TABS.map(([icon, name]) => <span key={name} data-on={name === on || undefined}><Icon name={icon} />{name}</span>)}</div>
)
