import { useState } from 'preact/hooks'
import type { Title } from './titles.ts'
import { Icon, Poster, useStory } from './parts.tsx'

const CODE = '482916'
const ON_TV: Title[] = ['Northbound, Slowly', 'Night Ferry', 'Copper Weather', 'Winter Frequency', 'Orbit of Small Things']

/** The TV shows six digits. Typed into Strimi, they sign the TV in. */
export function Tv() {
  const [typed, setTyped] = useState(CODE.length)
  const [on, setOn] = useState(true)
  const reset = (count: number): void => {
    setTyped(count)
    setOn(false)
  }
  const story = useStory(
    [...[...CODE].map((_, at) => [at ? 260 : 1500, () => setTyped(at + 1)] as const), [900, () => setOn(true)]],
    () => reset(0),
  )
  return (
    <div class="tv" data-scene="tv" data-step={on ? 'on' : 'code'} {...story.bind}>
      <div class="set dark-room">
        <div class="glass">
          {on ? (
            <div class="tv-home" aria-hidden="true">
              <b>Recently added</b>
              <div>{ON_TV.map((title, at) => <span key={title} data-on={at === 0 || undefined}><Poster of={title} /></span>)}</div>
            </div>
          ) : (
            <div class="tv-code"><span>Quick Connect</span><b>{CODE.slice(0, 3)} {CODE.slice(3)}</b></div>
          )}
        </div>
      </div>
      <div class="pair-code">
        <p class="said-so" role="status">{on ? <><Icon name="check" />It is signed in</> : 'Enter your 6-digit code'}</p>
        <p class="digits" role="img" aria-label={on ? `Code ${CODE}, signed in` : `Enter your 6-digit code: ${CODE.slice(0, typed)}`}>
          {[...CODE].map((digit, at) => <span key={at} data-next={(!on && at === typed) || undefined}>{at < typed ? digit : ''}</span>)}
        </p>
        {on
          ? <button class="button" type="button" onClick={() => reset(CODE.length)}><Icon name="again" />Start over</button>
          : <button class="button primary" type="button" onClick={() => (setTyped(CODE.length), setOn(true))}>Sign in this device</button>}
      </div>
    </div>
  )
}
