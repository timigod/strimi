import type { ComponentChildren } from 'preact'
import { useState } from 'preact/hooks'
import type { Title } from './titles.ts'
import { Icon, Mark, Phone, Poster, TabBar, useStory } from './parts.tsx'

/** What the three lines beside the phone say, in the order somebody lives them. */
export const STEPS = [
  'Make a link that works once.',
  'They join with their face, fingerprint or screen lock. There is no password.',
  'Remove someone and they are signed out at once.',
] as const
type Step = 0 | 1 | 2

const OTHERS = [['Claire', 'Here 20 min ago'], ['Sam', 'Here 1 day ago']] as const
/** Home as somebody new finds it: two of its rows, and nothing half watched yet. */
const HOME: [string, Title[]][] = [
  ['Recently added', ['Copper Weather', 'Night Ferry', 'Salt and Signal']],
  ['New films', ['The Glass Meadow', 'Harbor Lights', 'Nine Quiet Rooms']],
]

const Friend = ({ name, last, children }: { name: string; last: string; children?: ComponentChildren }) => (
  <li><i><b>{name[0]}</b></i><span><b>{name}</b><small>{last}</small></span>{children}</li>
)

/** One phone at a time: yours, then Hannah's, then yours again. */
export function Friends({ children }: { children: ComponentChildren }) {
  const [step, setStep] = useState<Step>(1)
  const [joined, setJoined] = useState(true)
  const [removed, setRemoved] = useState(false)
  /** Each line starts its own moment from the beginning. */
  const go = (to: Step): void => {
    setStep(to)
    setJoined(to === 2)
    setRemoved(false)
  }
  const story = useStory([[1800, () => go(1)], [2000, () => setJoined(true)]], () => go(0))
  const state = step === 0 ? 'link' : step === 1 ? (joined ? 'in' : 'invited') : removed ? 'removed' : 'friends'
  const hers = step === 1
  return (
    <div class="friends pair" data-scene="friends" data-step={state} {...story.bind}>
      <div class="words">
        {children}
        <ol class="moments">
          {STEPS.map((text, at) => (
            <li key={text}><button type="button" aria-pressed={step === at} onClick={() => go(at as Step)}>{text}</button></li>
          ))}
        </ol>
      </div>
      <div class="stand">
        <p class="whose" aria-hidden="true">{hers ? "Hannah's phone" : 'Your phone'}</p>
        {hers && !joined ? (
          <Phone label="Hannah's phone" dark>
            <div class="entry">
              <span class="lamp" aria-hidden="true"><Mark /></span>
              <h3>You are invited</h3>
              <span class="field" aria-hidden="true"><small>Your name</small><b>Hannah</b></span>
              <button class="button primary" type="button" onClick={() => setJoined(true)}><Icon name="key" />Join with a passkey</button>
              <p>You sign in with your face, your finger or your screen lock. There is no password.</p>
            </div>
          </Phone>
        ) : hers ? (
          <Phone label="Hannah's phone">
            <div class="page" aria-hidden="true">
              <span class="wordmark"><Mark />Strimi</span>
              {HOME.map(([name, titles]) => (
                <div class="row" key={name}>
                  <h3>{name}</h3>
                  <div class="rail posters">{titles.map((title) => <Poster key={title} of={title} />)}</div>
                </div>
              ))}
            </div>
            <TabBar on="Home" />
          </Phone>
        ) : (
          <Phone label="Your phone">
            <div class="page">
              <span class="wordmark" aria-hidden="true"><Mark />Strimi</span>
              <h3>Friends</h3>
              <ul class="people">
                {step === 2 && !removed && <Friend name="Hannah" last="Here just now"><button class="button danger" type="button" onClick={() => setRemoved(true)}>Remove</button></Friend>}
                {OTHERS.map(([name, last]) => <Friend key={name} name={name} last={last} />)}
              </ul>
              {removed && <button class="button primary" type="button" onClick={() => go(0)}><Icon name="plus" />Invite a friend</button>}
              <p class="toast" role="status">{removed ? 'Hannah no longer has access' : ''}</p>
            </div>
            <TabBar on="You" />
            {step === 0 && (
              <div class="sheet">
                <h3>Hannah's invite</h3>
                <p>Send this to Hannah. It works once, and is only shown now.</p>
                <code>watch.example.com/invite/<wbr />V41S9a5iVso</code>
                <button class="button primary" type="button" onClick={() => go(1)}><Icon name="send" />Send it</button>
              </div>
            )}
          </Phone>
        )}
      </div>
    </div>
  )
}
