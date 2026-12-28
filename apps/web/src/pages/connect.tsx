import type { JSX } from 'solid-js'
import { capabilities } from '../store.ts'
import { Dialog } from '../ui/parts.tsx'
import type { DialogHandle } from '../ui/parts.tsx'
import { toast } from '../ui/toasts.tsx'

export function Connect(): JSX.Element {
  let phone!: DialogHandle
  const copy = async (): Promise<void> => {
    try {
      await navigator.clipboard.writeText(`${location.origin}/app`)
      toast('Address copied')
    } catch {
      toast('Your browser did not allow copying')
    }
  }
  return (
    <div class="page narrow">
      <h1>Connect</h1>
      <section class="card">
        <h2>On your phone</h2>
        <p class="dim">Strimi opens full screen from your Home Screen, like any other app.</p>
        <div class="buttons">
          <button class="button primary" type="button" onClick={() => phone.open()}>Show me how</button>
        </div>
      </section>
      <section class="card">
        <h2>This Strimi</h2>
        <dl class="facts small">
          <Fact name="Address" value={location.host} />
          <Fact name="Watching here" value={capabilities()?.streaming.available ? 'Ready' : 'No media server yet'} />
        </dl>
      </section>
      <Dialog label="Add Strimi to your phone" ref={(handle) => (phone = handle)}>
        <h2>Add Strimi to your phone</h2>
        <ol class="steps">
          <li>Open this address in Safari on an iPhone, or Chrome on Android.</li>
          <li>Tap Share on an iPhone, or the menu in Chrome.</li>
          <li>Choose Add to Home Screen.</li>
        </ol>
        <div class="buttons">
          <button class="button primary" type="button" onClick={copy}>Copy address</button>
          <button class="button" type="button" onClick={() => phone.close()}>Done</button>
        </div>
      </Dialog>
    </div>
  )
}

function Fact(props: { name: string; value: string }): JSX.Element {
  return (
    <div>
      <dt>{props.name}</dt>
      <dd>{props.value}</dd>
    </div>
  )
}
