import { useState } from 'preact/hooks'
import { WIDE } from './titles.ts'
import { Choice, Icon, Mark, Phone, Picture, Poster, TabBar, useStory, Window } from './parts.tsx'

/** Nobody yet, the link is made, Hannah is in, Hannah is out. */
type Step = 'before' | 'invited' | 'in' | 'out'
/** On a phone only one of the two is on screen at a time. */
type Side = 'you' | 'friend'
const SIDES = [['you', 'Your screen'], ['friend', "Hannah's phone"]] as const
const FRIENDS = [['Claire', 'Active 20 minutes ago'], ['Sam', 'Active yesterday']] as const

export function Share() {
  const [step, setStep] = useState<Step>('in')
  const [side, setSide] = useState<Side>('you')
  const [news, setNews] = useState<Side>()
  const story = useStory(
    [[900, () => setStep('invited')], [1900, () => setSide('friend')], [900, () => setStep('in')], [1900, () => setSide('you')]],
    () => setStep('before'),
  )
  /** Whatever happens on one side shows on the other, so the other gets the dot. */
  const go = (next: Step, on: Side): void => {
    setStep(next)
    setNews(on === 'you' ? 'friend' : 'you')
  }
  const look = (at: Side): void => {
    setSide(at)
    setNews(undefined)
  }
  return (
    <div class="share" data-scene="share" data-step={step} data-side={side} {...story.bind}>
      <Choice label="Whose screen" options={SIDES} value={side} onChange={look} marked={news} />
      <div class="plate">
        <div class="side">
          <p class="whose">Your screen</p>
          <Window on="You">
            <div class="friends">
              <div class="friends-head">
                <h3>Friends</h3>
                {(step === 'before' || step === 'out') && <button class="button primary" type="button" onClick={() => go('invited', 'you')}><Icon name="plus" />Invite {step === 'out' ? 'Hannah again' : 'a friend'}</button>}
              </div>
              {step === 'invited' && (
                <div class="invite">
                  <b>Hannah's invite</b>
                  <span>Send this one-time link to Hannah. It will not be shown again.</span>
                  <code>watch.example.com/invite/<wbr />V41S9a5iVso</code>
                </div>
              )}
              <ul>
                {step === 'in' && (
                  <li class="arrived">
                    <i><b>H</b></i><span><b>Hannah</b><small>Active now</small></span>
                    <button class="button danger" type="button" onClick={() => go('out', 'you')}>Remove</button>
                  </li>
                )}
                {FRIENDS.map(([name, last]) => <li key={name}><i><b>{name[0]}</b></i><span><b>{name}</b><small>{last}</small></span></li>)}
              </ul>
              <p class="toast" role="status">{step === 'out' ? 'Hannah is signed out of Strimi' : step === 'in' ? 'Invite accepted' : ''}</p>
            </div>
          </Window>
        </div>
        <div class="side">
          <p class="whose">Hannah's phone</p>
          <Phone label="Hannah's phone">
            {step === 'in' ? (
              <>
                <div class="rows watching" aria-hidden="true">
                  <span class="wide"><Picture src={WIDE['Winter Frequency']} /></span>
                  <h3>Winter Frequency</h3>
                  <span class="preview-status"><Icon name="check" />Ready to watch</span>
                  <h3>Recently added</h3>
                  <div class="row posters">{(['Copper Weather', 'Night Ferry', 'Salt and Signal'] as const).map((title) => <span key={title}><Poster of={title} /></span>)}</div>
                </div>
                <TabBar />
              </>
            ) : (
              <div class="entry">
                <p class="wordmark"><Mark />Strimi</p>
                <h3>{step === 'invited' ? 'You are invited' : 'Sign in'}</h3>
                {step === 'invited'
                  ? <button class="button primary" type="button" onClick={() => go('in', 'friend')}><Icon name="key" />Join with a passkey</button>
                  : <span class="preview-status"><Icon name="key" />Passkey required</span>}
                <p>{step === 'invited' ? 'Sign in with your face, fingerprint, or screen lock. No password is required.' : step === 'out' ? 'Your Strimi session ended. The old passkey no longer works.' : 'A valid invite is required to create an account.'}</p>
              </div>
            )}
          </Phone>
        </div>
      </div>
    </div>
  )
}
