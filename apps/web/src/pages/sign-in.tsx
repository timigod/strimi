import { createSignal, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { messageOf, signIn } from '../store.ts'

export function SignIn(): JSX.Element {
  const [error, setError] = createSignal<string>()
  const [busy, setBusy] = createSignal(false)
  let code!: HTMLInputElement
  const submit = async (event: SubmitEvent): Promise<void> => {
    event.preventDefault()
    setBusy(true)
    setError(undefined)
    try {
      await signIn(code.value)
    } catch (reason) {
      setError(messageOf(reason))
    } finally {
      setBusy(false)
    }
  }
  return (
    <div class="page narrow">
      <form class="card form" onSubmit={submit}>
        <h1>Sign in</h1>
        <label class="field">
          <span>Your one-time code</span>
          <input class="input code" ref={code} name="code" required autocomplete="one-time-code" autocapitalize="characters" spellcheck={false} placeholder="XXXX-XXXX-XXXX-XXXX" aria-describedby="code-help" />
        </label>
        <p class="small dim" id="code-help">Whoever runs this Strimi can make you one. It lasts fifteen minutes.</p>
        <Show when={error()}>{(text) => <p class="error" role="alert">{text()}</p>}</Show>
        <button class="button primary" type="submit" disabled={busy()}>Sign in</button>
      </form>
    </div>
  )
}
