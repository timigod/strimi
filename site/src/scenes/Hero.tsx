import { useEffect, useRef, useState } from 'preact/hooks'
import { WIDE } from './titles.ts'
import type { Title } from './titles.ts'
import { Icon, Mark, PhoneTop, Picture, Poster, TabBar, TAB_NAMES, useSeen } from './parts.tsx'

/** `at` and `length` are seconds. `line` is what somebody is saying there. */
const TITLES = [
  { title: 'Night Ferry', label: 'S1 E1', at: 1534, length: 2880, line: 'There is one more on board than we sold tickets for.' },
  { title: 'Harbor Lights', label: '', at: 2210, length: 6720, line: 'That ship sank forty years ago.' },
  { title: 'Paper Satellites', label: '', at: 3630, length: 5820, line: 'Turn it up. That is our street.' },
] as const satisfies { title: Title & keyof typeof WIDE; label: string; at: number; length: number; line: string }[]
type At = 0 | 1 | 2

const ADDED: Title[] = ['Winter Frequency', 'Northbound, Slowly', 'Copper Weather', 'Lanterns over Osei', 'The Glass Meadow', 'Nine Quiet Rooms', 'Orbit of Small Things']

const clock = (seconds: number): string => {
  const [h, m, s] = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, Math.floor(seconds) % 60]
  return `${h ? `${h}:${String(m).padStart(2, '0')}` : m}:${String(s).padStart(2, '0')}`
}
const left = (seconds: number): string => {
  const minutes = Math.max(1, Math.round(seconds / 60))
  return `${minutes >= 60 ? `${Math.floor(minutes / 60)} h ` : ''}${minutes % 60} min left`
}

/** The app as it opens: Home, and the player behind any card. A desk gets a window and a phone gets a phone. */
export function Hero() {
  const [ref, seen] = useSeen<HTMLDivElement>(0.3)
  const [on, setOn] = useState<At>(0)
  const [open, setOpen] = useState(false)
  const [playing, setPlaying] = useState(false)
  const [places, setPlaces] = useState<number[]>(TITLES.map((film) => film.at))
  const film = TITLES[on]
  const place = places[on] ?? 0

  useEffect(() => {
    if (!playing || !seen) return
    const tick = setInterval(() => setPlaces((all) => all.map((at, index) => (index === on ? (at + 1) % (TITLES[on]?.length ?? 1) : at))), 1000)
    return () => clearInterval(tick)
  }, [playing, seen, on])

  // Whoever opened or closed the player with the keyboard stays where the action went.
  const moved = useRef(false)
  const toggle = useRef<HTMLButtonElement>(null)
  const cards = useRef<(HTMLButtonElement | null)[]>([])
  useEffect(() => {
    if (!moved.current) return
    moved.current = false
    ;(open ? toggle.current : cards.current[on])?.focus({ preventScroll: true })
  }, [open])
  const watch = (index: At): void => {
    moved.current = true
    setOn(index)
    setOpen(true)
    setPlaying(true)
  }
  const close = (): void => {
    moved.current = true
    setOpen(false)
    setPlaying(false)
  }
  const move = (to: number): void => setPlaces((all) => all.map((at, index) => (index === on ? Math.min(film.length - 1, Math.max(0, to)) : at)))

  return (
    <div class="hero" data-scene="hero" data-view={open ? 'player' : 'home'} data-playing={playing || undefined}>
      <div class="hero-device" ref={ref}>
        <div class="hero-screen">
          <PhoneTop />
          <div class="appbar" aria-hidden="true">
            <span class="wordmark"><Mark />Strimi</span>
            {TAB_NAMES.map((name) => <span key={name} data-on={name === 'Home' || undefined}>{name}</span>)}
          </div>
          <div class="rows" inert={open}>
            <h3>Continue watching</h3>
            <div class="rail going">
              {TITLES.map((one, index) => (
                <button key={one.title} type="button" ref={(element) => void (cards.current[index] = element)} aria-label={`Play ${one.title}`} onClick={() => watch(index as At)}>
                  <span class="wide"><Picture src={WIDE[one.title]} eager /><Icon name="play" /><i class="done" style={{ '--done': (places[index] ?? 0) / one.length }} /></span>
                  <b>{one.title}</b>
                  <small>{one.label && `${one.label} · `}{left(one.length - (places[index] ?? 0))}</small>
                </button>
              ))}
            </div>
            <h3>Recently added</h3>
            <div class="rail posters" aria-hidden="true">{ADDED.map((title) => <Poster key={title} of={title} eager />)}</div>
          </div>
          <TabBar on="Home" />
          <div class="player dark-room" role="group" aria-label={`${film.title}, in the player`} hidden={!open}>
            <span class="frame"><Picture src={WIDE[film.title]} eager /><p class="said">{film.line}</p></span>
            <div class="player-top">
              <button class="round" type="button" aria-label="Back to Home" onClick={close}><Icon name="back" /></button>
              <b class="now">{film.title}{film.label && <small>{film.label}</small>}</b>
            </div>
            <div class="controls">
              <button class="round" type="button" ref={toggle} aria-label={playing ? 'Pause' : 'Play'} onClick={() => setPlaying(!playing)}><Icon name={playing ? 'pause' : 'play'} /></button>
              <input
                class="scrub" type="range" min="0" max={film.length} step="10" value={place} aria-label="Playback position" aria-valuetext={clock(place)}
                style={{ '--done': place / film.length }} onInput={(event) => move(Number(event.currentTarget.value))}
              />
              <span class="time">{clock(place)} / {clock(film.length)}</span>
            </div>
          </div>
        </div>
      </div>
    </div>
  )
}
