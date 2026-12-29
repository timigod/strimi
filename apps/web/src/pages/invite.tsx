import { Match, Show, Switch, untrack } from 'solid-js'
import type { JSX } from 'solid-js'
import { land, route } from '../router.ts'
import { user } from '../store.ts'
import { Failed } from '../ui/cards.tsx'
import { useApi } from '../ui/data.ts'
import { Entry, useWayIn } from '../ui/entry.tsx'
import { Key } from '../ui/icons.tsx'
import { canUsePasskeys, makePasskey } from '../ui/passkey.ts'

export default function Invite(): JSX.Element {
  const { token } = untrack(route) as { token: string }
  const invite = useApi<{ valid: boolean; label: string | null }>(() => `/invites/${token}`)
  return (
    <Switch>
      <Match when={invite.value?.valid}><Join token={token} label={invite.value?.label ?? ''} /></Match>
      <Match when={invite.value || invite.status === 404 || invite.status === 410}>
        <Entry name="This invite has run out">
          <p>Ask for a new one. Each works once.</p>
          <Show when={user()}><button class="button primary wide-button" type="button" onClick={() => land('/app')}>Open Strimi</button></Show>
        </Entry>
      </Match>
      <Match when={invite.error}>{(text) => <Entry name="Not connected"><Failed text={text()} retry={invite.refresh} /></Entry>}</Match>
    </Switch>
  )
}

function Join(props: { token: string; label: string }): JSX.Element {
  const way = useWayIn(() => land('/app'))
  let name!: HTMLInputElement
  const join = (event: SubmitEvent): void => {
    event.preventDefault()
    void way.enter(() => makePasskey('/passkeys/register', { token: props.token, name: name.value.trim() }))
  }
  return (
    <Entry name="You are invited">
      <Show when={canUsePasskeys()} fallback={<p>This browser cannot make a passkey. Open the link in Safari or Chrome.</p>}>
        <form class="form" onSubmit={join}>
          <label class="field">
            <span>Your name</span>
            <input class="input" ref={name} name="name" required maxlength="50" autocomplete="given-name" value={props.label} />
          </label>
          <button class="button primary wide-button" type="submit" disabled={way.busy()}><Key /> Join with a passkey</button>
          <p class="small dim">You sign in with your face, your finger or your screen lock. There is no password.</p>
        </form>
      </Show>
      <way.Rest />
    </Entry>
  )
}
