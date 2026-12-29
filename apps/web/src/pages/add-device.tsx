import { createSignal, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { destination, land } from '../router.ts'
import { Entry, useWayIn } from '../ui/entry.tsx'
import { Key } from '../ui/icons.tsx'
import { canUsePasskeys, makePasskey } from '../ui/passkey.ts'

/** Opened on the new device, with a code from the one that is signed in already. */
export default function AddDevice(): JSX.Element {
  // After the # it never leaves this browser. It goes from the address bar too.
  const [code, setCode] = createSignal(decodeURIComponent(location.hash.slice(1)))
  const brought = code() !== ''
  history.replaceState(history.state, '', location.pathname + location.search)
  const way = useWayIn(() => land(destination()))
  const add = (event: SubmitEvent): void => {
    event.preventDefault()
    void way.enter(() => makePasskey('/passkeys/add-device', { code: code() }))
  }
  return (
    <Entry name="Add this device">
      <Show when={canUsePasskeys()} fallback={<p>This browser cannot make a passkey. Open the link in Safari or Chrome.</p>}>
        <form class="form" onSubmit={add}>
          <Show when={!brought}>
            <label class="field">
              <span>Code from your other device</span>
              <input class="input code" name="code" required autocomplete="one-time-code" autocapitalize="characters" spellcheck={false} value={code()} onInput={(event) => setCode(event.currentTarget.value)} />
            </label>
          </Show>
          <button class="button primary wide-button" type="submit" disabled={way.busy()}><Key /> Sign in on this device</button>
        </form>
      </Show>
      <way.Rest />
    </Entry>
  )
}
