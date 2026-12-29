import { agoWords } from '@strimi/core/wording'
import { createSignal, For, lazy, Show, Suspense } from 'solid-js'
import type { JSX } from 'solid-js'
import { call } from '../api.ts'
import { capabilities } from '../store.ts'
import { Failed, Waiting } from '../ui/cards.tsx'
import { attempt, useApi } from '../ui/data.ts'
import { DeviceLine, seconds } from '../ui/devices.tsx'
import type { Device } from '../ui/devices.tsx'
import { Dialog } from '../ui/dialog.tsx'
import type { DialogHandle } from '../ui/dialog.tsx'
import { Copy, Key } from '../ui/icons.tsx'
import { canUsePasskeys, makePasskey } from '../ui/passkey.ts'
import { copy } from '../ui/share.ts'
import { toast } from '../ui/toasts.tsx'

const Qr = lazy(() => import('../ui/qr.tsx'))

interface Passkey {
  id: string
  label: string | null
  createdAt: number
  lastUsedAt: number | null
}

export default function Devices(): JSX.Element {
  const answer = useApi<{ limit: number | null; devices: Device[] }>(() => '/devices')
  let sure!: DialogHandle
  const [leaving, setLeaving] = createSignal<Device>()
  const remove = async (device: Device): Promise<void> => {
    sure.close()
    if (await attempt(() => call('DELETE', `/devices/${device.kind}/${encodeURIComponent(device.id)}`))) toast(`${device.name} is signed out`)
    await answer.refresh()
  }
  return (
    <Show when={answer.value} fallback={answer.error ? <Failed text={answer.error} retry={answer.refresh} /> : <Waiting shape="rows" count={4} />}>
      {(value) => (
        <>
          <section class="section" aria-label="Signed in">
            <div class="section-head"><h2>Signed in</h2><span class="dim">{value().limit === null ? 'Unlimited' : `${value().devices.length} of ${value().limit}`}</span></div>
            <div class="lines">
              <For each={value().devices}>
                {(device) => (
                  <DeviceLine device={device}>
                    <Show when={!device.current}><button class="button" type="button" aria-label={`Sign out ${device.name}`} onClick={() => (setLeaving(device), sure.open())}>Sign out</button></Show>
                  </DeviceLine>
                )}
              </For>
            </div>
            <Show when={capabilities()?.passkeys.available}><Another /></Show>
          </section>
          <Show when={capabilities()?.passkeys.available}><Passkeys /></Show>
          <Dialog label={`Sign out ${leaving()?.name ?? ''}?`} ref={(handle) => (sure = handle)}>
            <p>{leaving()?.shared ? 'Every TV and app that uses the same app sign-in is signed out with it.' : 'Anything playing on it stops at once.'}</p>
            <div class="buttons">
              <button class="button danger" type="button" onClick={() => void remove(leaving() as Device)}>Sign out</button>
              <button class="button" type="button" onClick={() => sure.close()}>Keep it</button>
            </div>
          </Dialog>
        </>
      )}
    </Show>
  )
}

/** A picture the other device can look at. It is worth as much as a sign-in, so it runs out. */
function Another(): JSX.Element {
  let dialog!: DialogHandle
  const [link, setLink] = createSignal<{ code: string; url: string; expiresAt: number }>()
  const open = async (): Promise<void> => {
    const made = await attempt(() => call<{ code: string; url: string; expiresAt: number }>('POST', '/devices/add-link', {}))
    if (!made) return
    setLink(made)
    dialog.open()
  }
  const minutes = () => Math.round(((link()?.expiresAt ?? 0) - seconds()) / 60)
  return (
    <>
      <div class="buttons"><button class="button" type="button" onClick={open}>Add a phone or computer</button></div>
      <Dialog label="Add a phone or computer" ref={(handle) => (dialog = handle)} onClose={() => setLink(undefined)}>
        <Show when={link()}>
          {(made) => (
            <>
              <p>Point the other device's camera at this, or open the link on it.</p>
              <Suspense fallback={<div class="qr" />}><Qr text={made().url} /></Suspense>
              <div class="buttons centre"><button class="button primary" type="button" onClick={() => void copy(made().url, 'Link copied')}><Copy /> Copy link</button></div>
              <p class="small dim centre">Only for you. It signs in to your account, once, in the next {minutes()} minutes.</p>
            </>
          )}
        </Show>
      </Dialog>
    </>
  )
}

function Passkeys(): JSX.Element {
  const answer = useApi<{ passkeys: Passkey[] }>(() => '/devices/passkeys')
  let sure!: DialogHandle
  const [busy, setBusy] = createSignal(false)
  const [leaving, setLeaving] = createSignal<Passkey>()
  const add = async (): Promise<void> => {
    setBusy(true)
    if (await attempt(() => makePasskey('/devices/passkeys', {}))) toast('Passkey added')
    await answer.refresh()
    setBusy(false)
  }
  const remove = async (passkey: Passkey): Promise<void> => {
    sure.close()
    if (await attempt(() => call('DELETE', `/devices/passkeys/${encodeURIComponent(passkey.id)}`))) toast('Passkey removed')
    await answer.refresh()
  }
  return (
    <Show when={answer.value}>
      {(value) => (
        <section class="section" aria-label="Passkeys">
          <h2>Passkeys</h2>
          <div class="lines">
            <For each={value().passkeys}>
              {(passkey) => (
                <div class="line with-glyph">
                  <span class="line-glyph"><Key /></span>
                  <span class="what"><b>{passkey.label ?? 'Passkey'}</b><span>{passkey.lastUsedAt ? `Used ${agoWords(passkey.lastUsedAt, seconds()).toLowerCase()}` : `Added ${agoWords(passkey.createdAt, seconds()).toLowerCase()}`}</span></span>
                  <Show when={value().passkeys.length > 1}><button class="button" type="button" aria-label={`Remove ${passkey.label ?? 'passkey'}`} onClick={() => (setLeaving({ ...passkey }), sure.open())}>Remove</button></Show>
                </div>
              )}
            </For>
          </div>
          <Show when={canUsePasskeys()}><div class="buttons"><button class="button" type="button" disabled={busy()} onClick={add}>Add a passkey on this device</button></div></Show>
          <Dialog label={`Remove ${leaving()?.label ?? 'this passkey'}?`} ref={(handle) => (sure = handle)}>
            <p>It can no longer be used to sign in to Strimi.</p>
            <div class="buttons">
              <button class="button danger" type="button" onClick={() => void remove(leaving() as Passkey)}>Remove passkey</button>
              <button class="button" type="button" onClick={() => sure.close()}>Keep it</button>
            </div>
          </Dialog>
        </section>
      )}
    </Show>
  )
}
