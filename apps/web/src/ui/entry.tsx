/** What the pages that let somebody in have in common. */
import { createSignal, For, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { ApiError, call } from '../api.ts'
import type { Refusal } from '../api.ts'
import { messageOf, signedIn } from '../store.ts'
import { DeviceLine } from './devices.tsx'
import type { Device } from './devices.tsx'
import { Dialog } from './dialog.tsx'
import type { DialogHandle } from './dialog.tsx'
import { Mark } from './shell-icons.tsx'
import '../styles/forms.css'
import '../styles/entry.css'

interface Full {
  code?: string
  pending: string
  limit: number
  devices: Device[]
}

/** A dark room, a lamp, and the way in. */
export function Entry(props: { name: string; children: JSX.Element }): JSX.Element {
  return (
    <div class="entry on-art dark-room">
      <div class="lamp" aria-hidden="true"><Mark /></div>
      <div class="entry-words">
        <h1>{props.name}</h1>
        {props.children}
      </div>
    </div>
  )
}

/**
 * Tries a way in. When somebody is on as many devices as they may have, they
 * pick one to sign out, and then they are in.
 */
export function useWayIn(done?: () => void) {
  let sheet!: DialogHandle
  const [busy, setBusy] = createSignal(false)
  const [error, setError] = createSignal<string>()
  const [full, setFull] = createSignal<Full>()

  const enter = async (way: () => Promise<boolean>): Promise<void> => {
    setBusy(true)
    setError(undefined)
    try {
      if (await way()) {
        // The address first, so what opens is already the right page.
        done?.()
        await signedIn()
      }
    } catch (reason) {
      const { answer } = reason as Refusal
      if (reason instanceof ApiError && reason.code === 'device_limit_reached') {
        setFull(answer as Full)
        sheet.open()
      } else setError(messageOf(reason))
    } finally {
      setBusy(false)
    }
  }
  const replace = (device: Device) => async (): Promise<void> => {
    const pending = full()?.pending
    sheet.close()
    await enter(async () => (await call('POST', '/passkeys/login/replace', { pending, removeDeviceId: device.id }), true))
  }
  const Rest = (): JSX.Element => (
    <>
      <Show when={error()}>{(text) => <p class="error" role="alert">{text()}</p>}</Show>
      <Dialog label="Too many devices" ref={(handle) => (sheet = handle)}>
        <p>You can be on {full()?.limit} at once. Which one should make room?</p>
        <div class="lines">
          <For each={full()?.devices}>
            {(device) => <DeviceLine device={device}><button class="button" type="button" disabled={busy()} aria-label={`Sign out ${device.name}`} onClick={replace(device)}>Sign out</button></DeviceLine>}
          </For>
        </div>
      </Dialog>
    </>
  )
  return { busy, enter, Rest }
}
