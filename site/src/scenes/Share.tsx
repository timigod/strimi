import { useState } from 'preact/hooks'
import { WIDE } from './titles.ts'
import { Choice, Icon, Phone, Picture, Poster, TabBar, useStory, Window } from './parts.tsx'

/** Nobody yet, the link is made, Kemi is in, Kemi is out. */
type Step = 'before' | 'invited' | 'in' | 'out'
/** On a phone only one of the two is on screen at a time. */
type Side = 'you' | 'kemi'
const SIDES = [['you', 'Your screen'], ['kemi', "Kemi's phone"]] as const
const FRIENDS = [['Ada', 'Active 20 minutes ago'], ['Ben', 'Active yesterday']] as const

export function Share() {
  const [step, setStep] = useState<Step>('in')
  const [side, setSide] = useState<Side>('you')
  const [news, setNews] = useState<Side>()
  const story = useStory(
    [[900, () => setStep('invited')], [1900, () => setSide('kemi')], [900, () => setStep('in')], [1900, () => setSide('you')]],
    () => setStep('before'),
  )
  /** Whatever happens on one side shows on the other, so the other gets the dot. */
  const go = (next: Step, on: Side): void => {
    setStep(next)
    setNews(on === 'you' ? 'kemi' : 'you')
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
                {(step === 'before' || step === 'out') && <button class="button primary" type="button" onClick={() => go('invited', 'you')}><Icon name="plus" />Invite {step === 'out' ? 'Kemi again' : 'a friend'}</button>}
              </div>
              {step === 'invited' && (
                <div class="invite">
                  <b>Kemi's invite</b>
                  <span>Send this one-time link to Kemi. It will not be shown again.</span>
                  <code>watch.example.com/invite/<wbr />V41S9a5iVso</code>
                </div>
              )}
              <ul>
                {step === 'in' && (
                  <li class="arrived">
                    <i><b>K</b></i><span><b>Kemi</b><small>Active now</small></span>
                    <button class="button danger" type="button" onClick={() => go('out', 'you')}>Remove</button>
                  </li>
                )}
                {FRIENDS.map(([name, last]) => <li key={name}><i><b>{name[0]}</b></i><span><b>{name}</b><small>{last}</small></span></li>)}
              </ul>
              <p class="toast" role="status">{step === 'out' ? 'Kemi is signed out of Strimi' : step === 'in' ? 'Invite accepted' : ''}</p>
            </div>
          </Window>
        </div>
        <div class="side">
          <p class="whose">Kemi's phone</p>
          <Phone label="Kemi's phone">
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
                <p class="wordmark">Strimi</p>
                <h3>{step === 'invited' ? 'You are invited' : 'Sign in'}</h3>
                {step === 'invited'
                  ? <button class="button primary" type="button" onClick={() => go('in', 'kemi')}><Icon name="key" />Join with a passkey</button>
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

type Viewer = 'you' | 'friend'
export function AddedBy() {
  const [viewer, setViewer] = useState<Viewer>('you')
  return (
    <li class="tile">
      <div class="tile-art dark-room added">
        <Poster of="Lanterns over Osei" />
        <div>
          <b>Lanterns over Osei</b>
          <small class="ready">Ready</small>
          <small class="by" data-on={viewer === 'you' || undefined} aria-hidden={viewer !== 'you'}>Added by Kemi</small>
        </div>
      </div>
      <Choice label="Current viewer" options={[['you', 'Your view'], ['friend', 'Friend view']]} value={viewer} onChange={setViewer} />
      <h3>Requesters stay private</h3>
      <p>Only the owner can see who requested each title. Friends see the same library without that information.</p>
    </li>
  )
}
export const QuietLink = () => (
  <li class="tile">
    <div class="tile-art dark-room chat" aria-hidden="true">
      <p>Tonight?</p>
      <div>
        <Poster of="Harbor Lights" />
        <span><b>Harbor Lights (2024)</b><small>A lighthouse keeper logs a ship that sank forty years ago.</small><small class="address">watch.example.com/s/k3Vd</small></span>
      </div>
    </div>
    <h3>Share a title without sharing your activity</h3>
    <p>Signed-in friends open the title directly. Chat previews can show public title details (year, poster, and synopsis), while signed-out browsers see only the title and a sign-in option. Neither reveals who shared it or whether it is in your library.</p>
  </li>
)
const DEVICES = [['phone', 'iPhone'], ['connect', 'Living room TV'], ['laptop', 'Laptop'], ['phone', 'iPad'], ['connect', 'Bedroom TV']] as const
export const FiveDevices = () => (
  <li class="tile">
    <ul class="tile-art dark-room devices" aria-hidden="true">
      {DEVICES.map(([icon, name]) => <li key={name}><Icon name={icon} />{name}<i /></li>)}
    </ul>
    <h3>Five devices per friend</h3>
    <p>Browsers and TVs share a default five-slot limit (synced Infuse apps under a saved app login count as one slot). Adding another counted device requires removing one first. The owner can change or remove the limit.</p>
  </li>
)
