import { useEffect, useState } from 'preact/hooks'
import { WIDE } from './titles.ts'
import { Icon, Picture, Poster, useStory } from './parts.tsx'

/** Download timing in tenths of a second. The third episode stays incomplete. */
const EPISODES = [
  { name: 'Static', from: 6, to: 22 },
  { name: 'Whiteout', from: 14, to: 42 },
  { name: 'The Long Wave', from: 24, to: 160 },
  { name: 'Call Sign', from: 26, to: 58 },
  { name: 'Thaw', from: 34, to: 70 },
]
const LAST = 72

export function Request() {
  const [time, setTime] = useState(LAST)
  const [asked, setAsked] = useState(true)
  const start = (): void => {
    setTime(0)
    setAsked(true)
  }
  const story = useStory([[1100, start]], () => {
    setAsked(false)
    setTime(0)
  })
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
    <div class="request dark-room" data-scene="request" {...story.bind}>
      <div class="request-head">
        <span class="frame" data-on><Picture src={WIDE['Winter Frequency']} /></span>
        <Poster of="Winter Frequency" />
        <div>
          <h3>Winter Frequency</h3>
          <p>2025<span>5 episodes</span>Mystery</p>
          {!asked
            ? <button class="button primary" type="button" onClick={start}><Icon name="plus" />Add to Strimi</button>
            : ready
              ? <span class="button primary" aria-hidden="true"><Icon name="play" />Watch S1 E1</span>
              : <span class="button" aria-hidden="true">Downloading</span>}
        </div>
      </div>
      <ol class="episodes">
        {EPISODES.map((episode, at) => {
          const part = done(at)
          return (
            <li key={episode.name} data-ready={part === 1 || undefined}>
              <Icon name={part === 1 ? 'play' : 'film'} />
              <b>{at + 1}. {episode.name}</b>
              <small>{part === 1 ? 'Ready' : asked ? 'Downloading' : 'Not in library'}</small>
              <i class="done" style={{ '--done': part }} />
            </li>
          )
        })}
      </ol>
      <div class="request-foot">
        <Icon name={asked && !running ? 'lock' : 'film'} />
        <p role="status">{!asked ? 'This title is not in your library yet.' : running ? (ready ? `${ready} ${ready === 1 ? 'episode is' : 'episodes are'} ready. Start watching while the rest download.` : 'Searching...') : 'Episode 3 is still downloading. Strimi keeps episodes in order and will not skip ahead to episode 4.'}</p>
        {/* It keeps its room while the episodes arrive, so the card never changes size. */}
        <button class="replay" type="button" data-on={(asked && !running) || undefined} onClick={start}><Icon name="again" /><span>Replay</span></button>
      </div>
    </div>
  )
}
