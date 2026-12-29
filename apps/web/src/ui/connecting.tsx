/** The two ways a player signs in: a code it shows, or a name and a password it wants. */
import { createSignal, For, onMount, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { ApiError, call } from '../api.ts'
import type { Refusal } from '../api.ts'
import { messageOf } from '../store.ts'
import { attempt, refreshDevices, useApi } from './data.ts'
import { DeviceLine } from './devices.tsx'
import type { Device } from './devices.tsx'
import { Dialog } from './dialog.tsx'
import type { DialogHandle } from './dialog.tsx'
import type { Guides } from './guides.ts'
import { Check, Copy } from './icons.tsx'
import { copy } from './share.ts'
import { Words } from './words.tsx'

export function CodeEntry(props: { words: Guides['code']; flow: Guides['flow']; initialCode?: string }): JSX.Element {
  let input!: HTMLInputElement
  let submit!: HTMLButtonElement
  let sheet!: DialogHandle
  const [busy, setBusy] = createSignal(false)
  const [error, setError] = createSignal<string>()
  const [done, setDone] = createSignal(false)
  const [full, setFull] = createSignal<{ limit: number; devices: Device[] }>()
  const send = async (): Promise<void> => {
    setBusy(true)
    setError(undefined)
    try {
      await call('POST', '/connect/quick-connect', { code: input.value })
      refreshDevices()
      setDone(true)
    } catch (reason) {
      if (reason instanceof ApiError && reason.code === 'device_limit_reached') {
        setFull((reason as Refusal).answer as { limit: number; devices: Device[] })
        sheet.open()
      } else setError(messageOf(reason))
    } finally {
      setBusy(false)
    }
  }
  const makeRoom = async (device: Device): Promise<void> => {
    sheet.close()
    if (await attempt(() => call('DELETE', `/devices/${device.kind}/${encodeURIComponent(device.id)}`))) {
      refreshDevices()
      await send()
    }
  }
  onMount(() => { if (props.initialCode) submit.focus() })
  return (
    <div class="connect-card">
      <Show when={!done()} fallback={
        <div class="connected" role="status">
          <h3><Check /> It is signed in</h3>
          <ol><For each={props.flow}>{(part) => <li><b>{part.title}</b> <span class="dim">{part.text}</span></li>}</For></ol>
        </div>
      }>
        <form class="code-form" onSubmit={(event) => (event.preventDefault(), void send())}>
          <label class="field">
            <span>{props.words.label}</span>
            <input class="input digits" ref={input} name="tv-code" required inputmode="numeric" pattern="[0-9 ]{6,7}" maxlength="7" autocomplete="off" placeholder="000000" value={props.initialCode ?? ''} />
          </label>
          <button class="button primary" ref={submit} type="submit" disabled={busy()}>{props.words.button}</button>
        </form>
        <Show when={error()}>{(text) => <p class="error" role="alert">{text()}</p>}</Show>
      </Show>
      <Dialog label="Too many devices" ref={(handle) => (sheet = handle)}>
        <p>You can be on {full()?.limit} at once. Which one should make room?</p>
        <div class="lines">
          <For each={full()?.devices}>
            {(device) => (
              <DeviceLine device={device}>
                <Show when={!device.current}><button class="button" type="button" disabled={busy()} aria-label={`Sign out ${device.name}`} onClick={() => void makeRoom(device)}>Sign out</button></Show>
              </DeviceLine>
            )}
          </For>
        </div>
      </Dialog>
    </div>
  )
}

interface Login { configured: boolean; address: string; username?: string; password?: string }

export function AppLogin(props: { words: Guides['appLogin'] }): JSX.Element {
  let sure!: DialogHandle
  const login = useApi<Login>(() => '/connect/app-login')
  const [busy, setBusy] = createSignal(false)
  const [shown, setShown] = createSignal(false)
  const make = async (reset: boolean): Promise<void> => {
    setBusy(true)
    sure.close()
    await attempt(() => call('POST', '/connect/app-login', { reset }))
    await login.refresh()
    setBusy(false)
  }
  return (
    <div class="connect-card">
      <h3>{props.words.title}</h3>
      <Show when={login.value} fallback={<p class="dim">{login.error}</p>}>
        {(value) => (
          <Show when={value().configured} fallback={
            <>
              <p class="small">{props.words.warning}</p>
              <div class="buttons"><button class="button primary" type="button" disabled={busy()} onClick={() => void make(false)}>{props.words.button}</button></div>
            </>
          }>
            <dl class="login">
              <Copied name="Server Address" value={value().address} />
              <Copied name="Username" value={value().username ?? ''} />
              <Copied name="Password" value={value().password ?? ''} hidden={!shown()} />
            </dl>
            <div class="buttons">
              <button class="button" type="button" aria-pressed={shown()} onClick={() => setShown(!shown())}>{shown() ? 'Hide password' : 'Show password'}</button>
              <button class="link small dim" type="button" disabled={busy()} onClick={() => sure.open()}>Make a new password</button>
            </div>
            <p class="small"><Words text={props.words.tip} /></p>
          </Show>
        )}
      </Show>
      <Dialog label="Make a new password?" ref={(handle) => (sure = handle)}>
        <p>{props.words.reset}</p>
        <div class="buttons">
          <button class="button danger" type="button" onClick={() => void make(true)}>Make a new one</button>
          <button class="button" type="button" onClick={() => sure.close()}>Keep this one</button>
        </div>
      </Dialog>
    </div>
  )
}

/** Something to type into another device, or to take along in one tap. */
export function Copied(props: { name: string; value: string; hidden?: boolean }): JSX.Element {
  return (
    <div class="copied">
      <dt>{props.name}</dt>
      <dd>{props.hidden ? '••••••••••••' : props.value}</dd>
      <button class="round" type="button" aria-label={`Copy ${props.name.toLowerCase()}`} onClick={() => void copy(props.value, `${props.name} copied`)}><Copy /></button>
    </div>
  )
}
