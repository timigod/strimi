import { createSignal, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { call } from '../api.ts'
import { capabilities, setRecovered } from '../store.ts'
import { Entry, useWayIn } from '../ui/entry.tsx'
import { Key } from '../ui/shell-icons.tsx'

export default function SignIn(): JSX.Element {
  let byCode = false
  const way = useWayIn(() => setRecovered(byCode))
  const passkeys = () => capabilities()?.passkeys.available === true && isSecureContext && 'PublicKeyCredential' in window
  const [typing, setTyping] = createSignal(!passkeys())
  let code: HTMLInputElement | undefined
  const submit = (event: SubmitEvent): void => {
    event.preventDefault()
    void way.enter(async () => {
      byCode = true
      await call('POST', '/session', { code: code?.value ?? '' })
      return true
    })
  }
  return (
    <Entry name="Sign in">
      <Show when={passkeys()}>
        <button class="button primary wide-button" type="button" disabled={way.busy()} onClick={() => { byCode = false; void way.enter(async () => (await import('../ui/passkey.ts')).usePasskey()) }}><Key /> Use your passkey</button>
      </Show>
      <Show when={typing()} fallback={<button class="link" type="button" onClick={() => (setTyping(true), code?.focus())}>Use a code instead</button>}>
        <form class="form" onSubmit={submit}>
          <label class="field">
            <span>One-time code</span>
            <input class="input code" ref={code} name="code" required autocomplete="one-time-code" autocapitalize="characters" spellcheck={false} placeholder="XXXX-XXXX-XXXX-XXXX" aria-describedby="code-help" />
          </label>
          <p class="small dim" id="code-help">Whoever runs this Strimi can make you one. It lasts fifteen minutes.</p>
          <button class="button wide-button" classList={{ primary: !passkeys() }} type="submit" disabled={way.busy()}>Sign in</button>
        </form>
      </Show>
      <way.Rest />
    </Entry>
  )
}
