import { createSignal, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { capabilities, setRecovered } from '../store.ts'
import { attempt, refreshDevices } from './data.ts'
import { canUsePasskeys, makePasskey } from './passkey.ts'
import { toast } from './toasts.tsx'
import '../styles/save-passkey.css'

export default function SavePasskey(props: { prompt?: boolean }): JSX.Element {
  const [busy, setBusy] = createSignal(false)
  const save = async (): Promise<void> => {
    setBusy(true)
    if (await attempt(() => makePasskey('/passkeys/add', {}))) {
      setRecovered(false)
      refreshDevices()
      toast('Passkey saved on this device')
    }
    setBusy(false)
  }
  return (
    <Show when={capabilities()?.passkeys.available && canUsePasskeys()}>
      <div class={props.prompt ? 'passkey-prompt' : 'buttons'}>
        <button class="button" type="button" disabled={busy()} onClick={save}>Save a passkey on this device</button>
        <Show when={props.prompt}><button class="link" type="button" onClick={() => setRecovered(false)}>Not now</button></Show>
      </div>
    </Show>
  )
}
