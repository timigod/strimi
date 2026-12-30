import { useState } from 'preact/hooks'
import type { Title } from './titles.ts'
import { Icon, Poster, useStory } from './parts.tsx'

const SETS = {
  samsung: { name: 'Samsung TV', store: 'Samsung App Store', app: 'Jellyfin' },
  lg: { name: 'LG TV', store: 'LG Content Store', app: 'Jellyfin' },
  roku: { name: 'Roku', store: 'Roku Channel Store', app: 'Moonfin' },
  fire: { name: 'Fire TV', store: 'Amazon Appstore', app: 'Moonfin' },
  apple: { name: 'Apple TV', store: 'App Store', app: 'Moonfin' },
  google: { name: 'Google TV', store: 'Google Play Store', app: 'Moonfin' },
}
type Kind = keyof typeof SETS
const ASKED = ['samsung', 'lg', 'roku', 'fire', 'apple'] as const
const CODE = '482916'
const ON_TV: Title[] = ['Northbound, Slowly', 'Night Ferry', 'Copper Weather', 'Winter Frequency', 'Orbit of Small Things']

type Step = 'store' | 'which' | 'code' | 'on'

export function Tv() {
  const [step, setStep] = useState<Step>('code')
  const [kind, setKind] = useState<Kind>('samsung')
  const story = useStory([[2600, () => setStep('which')], [2600, () => setStep('code')]], () => setStep('store'))
  const set = SETS[kind]
  const pick = (next: Kind): void => {
    setKind(next)
    setStep('code')
  }
  return (
    <div class="tv" data-scene="tv" data-step={step} {...story.bind}>
      <div class="set dark-room">
        <div class="glass">
          {step === 'on' ? (
            <div class="tv-home">
              <b>Recently added</b>
              <div>{ON_TV.map((title, at) => <span key={title} data-on={at === 0 || undefined}><Poster of={title} /></span>)}</div>
            </div>
          ) : step === 'code' ? (
            <div class="tv-code"><span>Quick Connect</span><b>{CODE.slice(0, 3)} {CODE.slice(3)}</b><small>Enter this code on your phone or computer</small></div>
          ) : (
            <div class="tv-apps" aria-hidden="true">
              <p>Home<b>Apps</b><i /><i /></p>
              <div>{Array.from({ length: 8 }, (_, at) => <span key={at} data-tell={(step === 'store' ? at === 5 : at === 2) || undefined}>{at === 5 && step === 'store' && <Icon name="play" />}{at === 2 && step === 'which' && <b>Apps</b>}</span>)}</div>
            </div>
          )}
        </div>
      </div>
      <div class="finder">
        {step === 'store' && (
          <>
            <p class="step">Step 1 of 2</p>
            <h3>Do you see the Google Play Store?</h3>
            <p>Press Home on the remote, then open Apps.</p>
            <div class="answers">
              <button type="button" onClick={() => pick('google')}>Yes, Google Play is listed<Icon name="next" /></button>
              <button type="button" onClick={() => setStep('which')}>No, it is not listed<Icon name="next" /></button>
            </div>
          </>
        )}
        {step === 'which' && (
          <>
            <button class="back" type="button" onClick={() => setStep('store')}>Back</button>
            <p class="step">Step 2 of 2</p>
            <h3>Choose your TV platform</h3>
            <p>No compatible app? Use a streaming stick and choose its platform.</p>
            <div class="answers two">{ASKED.map((id) => <button key={id} type="button" onClick={() => pick(id)}>{SETS[id].name}<Icon name="next" /></button>)}</div>
          </>
        )}
        {step === 'code' && (
          <>
            <button class="back" type="button" onClick={() => setStep(kind === 'google' ? 'store' : 'which')}>Back</button>
            <p class="step">{set.name}</p>
            <h3>Install {set.app}</h3>
            {kind === 'samsung' && <p>For Samsung TVs from 2021 or later. On older TVs, use a streaming stick.</p>}
            <ol>
              <li>Install it from the {set.store}.</li>
              <li>Enter the server address shown in Strimi.</li>
              <li>Choose Quick Connect in the TV app. Enter its six-digit code in Strimi.</li>
            </ol>
            <p class="digits" aria-label={`The code is ${CODE}`}>{[...CODE].map((digit, at) => <span key={at}>{digit}</span>)}</p>
            <button class="button primary" type="button" onClick={() => setStep('on')}>Connect this TV</button>
          </>
        )}
        {step === 'on' && (
          <>
            <p class="step"><Icon name="check" />{set.name}</p>
            <h3>TV connected</h3>
            <p>Open your library on the TV to start watching.</p>
            <button class="button" type="button" onClick={() => setStep('store')}>Connect another TV</button>
          </>
        )}
      </div>
    </div>
  )
}
