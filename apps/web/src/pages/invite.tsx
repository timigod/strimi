import { Match, Show, Switch, untrack } from 'solid-js'
import type { JSX } from 'solid-js'
import { call } from '../api.ts'
import { destination, land, route } from '../router.ts'
import { forget, user } from '../store.ts'
import { turnOffAlerts } from '../ui/alerts.ts'
import { Failed } from '../ui/cards.tsx'
import { attempt, useApi } from '../ui/data.ts'
import { Entry, useWayIn } from '../ui/entry.tsx'
import { Key } from '../ui/icons.tsx'
import { canUsePasskeys, makePasskey } from '../ui/passkey.ts'

export default function Invite(): JSX.Element {
  const { token } = untrack(route) as { token: string }
  const invite = useApi<{ valid: boolean; label: string | null }>(() => `/invites/${token}`)
  return (
    <Switch>
      <Match when={user()}>
        {(me) => (
          <Entry name="You are signed in">
            <button class="button primary wide-button" type="button" onClick={() => land(destination())}>Continue as {me().name}</button>
            <button class="link" type="button" onClick={async () => {
              await turnOffAlerts().catch(() => undefined)
              if (await attempt(async () => (await call('DELETE', '/session'), true))) forget()
            }}>Sign out to use this invite</button>
          </Entry>
        )}
      </Match>
      <Match when={invite.value?.valid}><Join token={token} label={invite.value?.label ?? ''} /></Match>
      <Match when={invite.value || invite.status === 404 || invite.status === 410}>
        <Entry name="This invite has run out">
          <p>Ask for a new one. Each works once.</p>
          <button class="button" type="button" onClick={() => land(destination())}>Sign in</button>
        </Entry>
      </Match>
      <Match when={invite.error}>{(text) => <Entry name="Not connected"><Failed text={text()} retry={invite.refresh} /></Entry>}</Match>
    </Switch>
  )
}

function Join(props: { token: string; label: string }): JSX.Element {
  const way = useWayIn(() => land(destination()))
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
      <button class="link" type="button" onClick={() => land(destination())}>Sign in instead</button>
      <way.Rest />
    </Entry>
  )
}
