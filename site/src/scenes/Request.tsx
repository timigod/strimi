import { useEffect, useState } from 'preact/hooks'
import { WIDE } from './titles.ts'
import { Icon, Picture, Poster, useStory } from './parts.tsx'

/** Download timing in tenths of a second. They arrive in order, and the last three are still on their way at the end. */
const EPISODES = [
  { name: 'Static', from: 6, to: 22 },
  { name: 'Whiteout', from: 14, to: 42 },
  { name: 'The Long Wave', from: 24, to: 96 },
  { name: 'Call Sign', from: 34, to: 150 },
  { name: 'Thaw', from: 44, to: 260 },
]
const LAST = 72

/** A title nobody has yet. One press, and it starts to arrive, first episode first. */
export function Request() {
  const [time, setTime] = useState(LAST)
  const [asked, setAsked] = useState(true)
  const start = (): void => {
    setTime(0)
    setAsked(true)
  }
  const rewind = (): void => {
    setAsked(false)
    setTime(0)
  }
  const story = useStory([[1400, start]], rewind)
  const running = asked && time < LAST
  useEffect(() => {
    if (!running || !story.seen) return
    const tick = setInterval(() => setTime((now) => Math.min(LAST, now + 1)), 100)
    return () => clearInterval(tick)
  }, [running, story.seen])

  const done = (at: number): number => {
    const episode = EPISODES[at]
    return asked && episode ? Math.min(1, Math.max(0, (time - episode.from) / (episode.to - episode.from))) : 0
  }
  const ready = EPISODES.filter((_, at) => done(at) === 1).length
  return (
    <div class="request" data-scene="request" data-step={!asked ? 'missing' : ready ? 'ready' : 'coming'} {...story.bind}>
      <div class="request-top dark-room">
        <Picture src={WIDE['Winter Frequency']} />
        <Poster of="Winter Frequency" />
        <div>
          <h3>Winter Frequency</h3>
          <p>2025 · 5 episodes</p>
        </div>
      </div>
      <div class="request-act">
        {!asked
          ? <button class="button primary" type="button" onClick={start}><Icon name="plus" />Add to Strimi</button>
          : <button class="button" type="button" onClick={rewind}><Icon name="again" />Start over</button>}
        <p role="status">{!asked ? 'Not here yet' : ready ? `${ready} of ${EPISODES.length} episodes are ready` : 'On its way'}</p>
      </div>
      <ol class="episodes">
        {EPISODES.map((episode, at) => {
          const part = done(at)
          return (
            <li key={episode.name} data-ready={part === 1 || undefined}>
              <span class="number">{part === 1 ? <Icon name="play" /> : at + 1}</span>
              <b>{episode.name}</b>
              {part === 1 ? <small>Ready</small> : asked && <i class="done" style={{ '--done': part }} />}
            </li>
          )
        })}
      </ol>
    </div>
  )
}
