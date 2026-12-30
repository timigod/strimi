import { useEffect, useRef, useState } from 'preact/hooks'
import { WIDE } from './titles.ts'
import type { Title } from './titles.ts'
import { Icon, Phone, Picture, Poster, TabBar, useSeen, wantsStill, Window } from './parts.tsx'

/** `at` and `length` are seconds. `line` is what somebody is saying there. */
const TITLES = [
  { title: 'Night Ferry', label: 'S1 E1', at: 1534, length: 2880, line: 'There is one more on board than we sold tickets for.' },
  { title: 'Harbor Lights', label: '', at: 2210, length: 6720, line: 'That ship sank forty years ago.' },
  { title: 'Paper Satellites', label: '', at: 3630, length: 5820, line: 'Turn it up. That is our street.' },
] as const satisfies { title: Title & keyof typeof WIDE; label: string; at: number; length: number; line: string }[]
type At = 0 | 1 | 2

const ADDED: Title[] = ['Winter Frequency', 'Northbound, Slowly', 'Copper Weather', 'Lanterns over Osei', 'The Glass Meadow', 'Nine Quiet Rooms', 'Orbit of Small Things']
const ON_PHONE: Title[] = ['Orbit of Small Things', 'The Glass Meadow', 'Winter Frequency']

const clock = (seconds: number): string => {
  const [h, m, s] = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, Math.floor(seconds) % 60]
  return `${h ? `${h}:${String(m).padStart(2, '0')}` : m}:${String(s).padStart(2, '0')}`
}
const left = (seconds: number): string => {
  const minutes = Math.max(1, Math.round(seconds / 60))
  return `${minutes >= 60 ? `${Math.floor(minutes / 60)} h ` : ''}${minutes % 60} min left`
}

/** One place, three screens: what plays in the player moves the bars on the other two. A phone gets the player and one row. */
export function Hero() {
  const [ref, seen] = useSeen<HTMLDivElement>(0.3)
  const [on, setOn] = useState<At>(0)
  const [playing, setPlaying] = useState(false)
  const [places, setPlaces] = useState<number[]>(TITLES.map((film) => film.at))
  const film = TITLES[on]
  const place = places[on] ?? 0
  const pressed = useRef(false)

  // It starts by itself once, and never where somebody asked for less movement.
  useEffect(() => {
    if (seen && !pressed.current && !wantsStill()) setPlaying(true)
  }, [seen])
  useEffect(() => {
    if (!playing || !seen) return
    const tick = setInterval(() => setPlaces((all) => all.map((at, index) => (index === on ? (at + 1) % (TITLES[on]?.length ?? 1) : at))), 1000)
    return () => clearInterval(tick)
  }, [playing, seen, on])

  const move = (to: number): void => {
    pressed.current = true
    setPlaces((all) => all.map((at, index) => (index === on ? Math.min(film.length - 1, Math.max(0, to)) : at)))
  }
  const toggle = (): void => {
    pressed.current = true
    setPlaying(!playing)
  }
  const watch = (index: At): void => {
    pressed.current = true
    setOn(index)
    setPlaying(index !== on || !playing)
  }
  const cards = (small: boolean) => TITLES.map((one, index) => {
    const at = places[index] ?? 0
    const inside = (
      <>
        <span class="wide"><Picture src={WIDE[one.title]} eager /><Icon name={index === on && playing ? 'pause' : 'play'} /><i class="done" style={{ '--done': at / one.length }} /></span>
        <b>{one.title}</b>
        <small>{one.label && <span>{one.label} · </span>}{left(one.length - at)}</small>
      </>
    )
    return small
      ? <span key={one.title} class="going">{inside}</span>
      : <button key={one.title} class="going" type="button" aria-label={`${index === on && playing ? 'Pause' : 'Play'} ${one.title}`} aria-current={index === on || undefined} onClick={() => watch(index as At)}>{inside}</button>
  })

  return (
    <figure class="hero" data-scene="hero" data-playing={playing || undefined}>
      <div class="hero-light" aria-hidden="true">
        {TITLES.map((one, index) => <img key={one.title} src={WIDE[one.title]} alt="" data-on={index === on || undefined} />)}
      </div>
      <div class="hero-stage" ref={ref}>
        <Window on="Home">
          <div class="rows">
            <h3>Continue watching</h3>
            <div class="row">{cards(false)}</div>
            <h3>Recently added</h3>
            <div class="row posters" aria-hidden="true">{ADDED.map((title) => <span key={title}><Poster of={title} /><b>{title}</b></span>)}</div>
          </div>
        </Window>
        <div class="player dark-room" role="group" aria-label={`${film.title}, in the player`}>
          {TITLES.map((one, index) => <span key={one.title} class="frame" data-on={index === on || undefined}><Picture src={WIDE[one.title]} eager /></span>)}
          <p class="said" key={film.title}>{film.line}</p>
          <div class="chrome">
            <b class="chrome-title">{film.title}{film.label && <small>{film.label}</small>}</b>
            <button class="big-play" type="button" aria-label={playing ? 'Pause' : 'Play'} onClick={toggle}><Icon name={playing ? 'pause' : 'play'} /></button>
            <input
              class="scrub" type="range" min="0" max={film.length} step="10" value={place} aria-label="Playback position" aria-valuetext={clock(place)}
              style={{ '--done': place / film.length }} onInput={(event) => move(Number(event.currentTarget.value))}
            />
            <span class="time">{clock(place)} / {clock(film.length)}</span>
            <span class="chrome-tools" aria-hidden="true"><Icon name="captions" /><Icon name="expand" /></span>
          </div>
        </div>
        <div class="strip dark-room">
          <h3>Continue watching</h3>
          <div>{cards(false)}</div>
        </div>
        <Phone>
          <div class="rows" aria-hidden="true">
            <h3>Continue watching</h3>
            <div class="row" style={{ '--on': on }}>{cards(true)}</div>
            <h3>Recently added</h3>
            <div class="row posters">{ON_PHONE.map((title) => <span key={title}><Poster of={title} /><b>{title}</b></span>)}</div>
          </div>
          <TabBar />
        </Phone>
      </div>
      <figcaption>Pick up where you left off across browser, phone, and TV apps that save progress to your media server.</figcaption>
    </figure>
  )
}
