import { agoWords, dayWords, eventWords } from '@strimi/core/wording'
import { createMemo, createSignal, For, onCleanup, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { call } from '../api.ts'
import { back, query, setSearch } from '../router.ts'
import { user } from '../store.ts'
import { Empty, Failed, Tabs, Waiting } from '../ui/cards.tsx'
import { attempt, refreshDevices, today, useApi } from '../ui/data.ts'
import { DeviceLine, seconds } from '../ui/devices.tsx'
import type { Device } from '../ui/devices.tsx'
import { Dialog } from '../ui/dialog.tsx'
import type { DialogHandle } from '../ui/dialog.tsx'
import { Copy, Next, Plus, Share } from '../ui/icons.tsx'
import { copy, send } from '../ui/share.ts'
import { toast } from '../ui/toasts.tsx'
import '../styles/forms.css'
import '../styles/you.css'
import '../styles/manage.css'

interface Friend {
  id: string
  name: string
  isOwner: boolean
  isAdmin: boolean
  deviceLimit: number | null
  invitedByName: string | null
  lastSeenAt: number | null
  canManage: boolean
}

interface Invite {
  hash: string
  label: string | null
  expiresAt: number
  unlimited: boolean
  createdByName: string | null
}

const VIEWS = [['people', 'People'], ['sign-ins', 'Sign-ins']] as const
const LIMITS = [1, 2, 3, 4, 5]

export default function Manage(): JSX.Element {
  const view = () => (new URLSearchParams(query()).get('tab') === 'sign-ins' ? 'sign-ins' : 'people')
  return (
    <div class="page narrow">
      <h1>Friends</h1>
      <Show when={user()?.isOwner || user()?.isAdmin} fallback={<div class="empty"><p>Only the owner or an admin can open this.</p><button class="button" type="button" onClick={back}>Back</button></div>}>
        <Tabs label="What to show" tabs={VIEWS} value={view()} onChange={(next) => setSearch(next === 'people' ? '' : `?tab=${next}`)} />
        <Show when={view() === 'people'} fallback={<SignIns />}><People /></Show>
      </Show>
    </div>
  )
}

function People(): JSX.Element {
  const friends = useApi<{ friends: Friend[] }>(() => '/manage/friends')
  const invites = useApi<{ invites: Invite[] }>(() => '/manage/invites')
  let sheet!: DialogHandle
  const [open, setOpen] = createSignal<string>()
  const chosen = () => friends.value?.friends.find((one) => one.id === open())
  const canOpen = (friend: Friend) => friend.canManage || user()?.isOwner || (user()?.isAdmin && !friend.isOwner)
  const cancel = async (invite: Invite): Promise<void> => {
    if (await attempt(() => call('POST', `/manage/invites/${invite.hash}/cancel`, {}))) toast('Invite cancelled')
    await invites.refresh()
  }
  const about = (friend: Friend): string => [
    friend.isOwner ? 'Owner' : friend.isAdmin ? 'Can invite' : undefined,
    friend.lastSeenAt ? `Here ${agoWords(friend.lastSeenAt, seconds()).toLowerCase()}` : 'Not here yet',
  ].filter(Boolean).join(' · ')
  const lasts = (invite: Invite): string => {
    const days = Math.ceil((invite.expiresAt - seconds()) / 86_400)
    return `${days <= 1 ? 'Runs out today' : `Works for ${days} more days`}${invite.createdByName && invite.createdByName !== user()?.name ? ` · from ${invite.createdByName}` : ''}`
  }
  return (
    <Show when={friends.value} fallback={friends.error ? <Failed text={friends.error} retry={friends.refresh} /> : <Waiting shape="rows" count={5} />}>
      {(value) => (
        <>
          <InviteButton made={invites.refresh} />
          <Show when={invites.value?.invites.length}>
            <section class="section" aria-label="Open invites">
              <h2>Open invites</h2>
              <div class="lines">
                <For each={invites.value?.invites}>
                  {(invite) => (
                    <div class="line">
                      <span class="what"><b>{invite.label ?? 'Invite'}</b><span>{lasts(invite)}</span></span>
                      <button class="button" type="button" aria-label={`Cancel the invite for ${invite.label ?? 'somebody'}`} onClick={() => void cancel(invite)}>Cancel</button>
                    </div>
                  )}
                </For>
              </div>
            </section>
          </Show>
          <section class="section" aria-label="People">
            <ul class="people">
              <For each={value().friends}>
                {(friend) => (
                  <li>
                    <button class="person" type="button" disabled={!canOpen(friend)} onClick={() => (setOpen(friend.id), sheet.open())}>
                      <span class="initial" aria-hidden="true">{[...friend.name][0]?.toUpperCase()}</span>
                      <span class="what"><b>{friend.name}</b><span>{about(friend)}</span></span>
                      <Show when={canOpen(friend)}><Next /></Show>
                    </button>
                  </li>
                )}
              </For>
            </ul>
          </section>
          <Dialog label={chosen()?.name ?? 'Friend'} ref={(handle) => (sheet = handle)} onClose={() => setOpen(undefined)}>
            <Show when={open()} keyed>
              <Show when={chosen()}>{(friend) => (
                <Show when={friend().canManage} fallback={<Recovery friend={friend()} />}>
                  <Person friend={friend()} refresh={friends.refresh} close={() => sheet.close()} />
                </Show>
              )}</Show>
            </Show>
          </Dialog>
        </>
      )}
    </Show>
  )
}

function InviteButton(props: { made: () => Promise<void> }): JSX.Element {
  let dialog!: DialogHandle
  let name!: HTMLInputElement
  let days!: HTMLSelectElement
  let unlimited: HTMLInputElement | undefined
  const [busy, setBusy] = createSignal(false)
  const [link, setLink] = createSignal<{ url: string; label: string }>()
  const make = async (event: SubmitEvent): Promise<void> => {
    event.preventDefault()
    setBusy(true)
    const label = name.value.trim()
    const answer = await attempt(() => call<{ url: string }>('POST', '/manage/invites', { label, days: Number(days.value), ...(unlimited?.checked && { unlimited: true }) }))
    setBusy(false)
    if (!answer) return
    setLink({ url: answer.url, label })
    await props.made()
  }
  return (
    <>
      <div class="buttons"><button class="button primary" type="button" onClick={() => dialog.open()}><Plus /> Invite a friend</button></div>
      <Dialog label={link() ? `${link()?.label}'s invite` : 'Invite a friend'} ref={(handle) => (dialog = handle)} onClose={() => setLink(undefined)}>
        <Show when={link()} fallback={
          <form class="form" onSubmit={make}>
            <label class="field"><span>Their name</span><input class="input" ref={name} name="friend" required maxlength="50" autocomplete="off" /></label>
            <label class="field"><span>The link works for</span>
              <select class="input" ref={days}><option value="1">1 day</option><option value="7" selected>7 days</option><option value="30">30 days</option></select>
            </label>
            <Show when={user()?.isOwner}>
              <label class="switch whole"><span>As many devices as they like</span><input type="checkbox" ref={unlimited} /></label>
            </Show>
            <button class="button primary" type="submit" disabled={busy()}>Make the link</button>
          </form>
        }>
          {(made) => (
            <>
              <p>Send this to {made().label}. It works once, and is only shown now.</p>
              <p class="link-text">{made().url}</p>
              <div class="buttons">
                <button class="button primary" type="button" onClick={(event) => void send('Join me on Strimi', made().url, event.currentTarget)}><Share /> Send it</button>
                <button class="button" type="button" onClick={() => void copy(made().url, 'Link copied')}><Copy /> Copy link</button>
              </div>
            </>
          )}
        </Show>
      </Dialog>
    </>
  )
}

function Recovery(props: { friend: Friend }): JSX.Element {
  const [busy, setBusy] = createSignal(false)
  let expiry: ReturnType<typeof setTimeout>
  onCleanup(() => clearTimeout(expiry))
  const [recovery, setRecovery] = createSignal<{ code: string; expiresAt: number }>()
  const recover = async (): Promise<void> => {
    setBusy(true)
    const made = await attempt(() => call<{ code: string; expiresAt: number }>('POST', `/manage/users/${props.friend.id}/sign-in-code`, {}))
    if (made?.code) {
      setRecovery(made)
      expiry = setTimeout(() => setRecovery(undefined), Math.max(0, made.expiresAt * 1000 - Date.now()))
    }
    setBusy(false)
  }
  return (
    <Show when={user()?.isOwner || (user()?.isAdmin && !props.friend.isOwner)}>
      <Show when={recovery()} fallback={<button class="button" type="button" disabled={busy()} onClick={recover}>Make sign-in code</button>}>
        {(made) => (
          <div class="form">
            <p>Send this only to {props.friend.name}. It works once for 15 minutes.</p>
            <strong class="link-text">{made().code}</strong>
            <button class="button" type="button" onClick={() => void copy(made().code, 'Code copied')}><Copy /> Copy</button>
          </div>
        )}
      </Show>
    </Show>
  )
}

function Person(props: { friend: Friend; refresh: () => Promise<void>; close: () => void }): JSX.Element {
  const devices = useApi<{ devices: Device[] }>(() => `/manage/friends/${props.friend.id}/devices`)
  const [busy, setBusy] = createSignal(false)
  const [sure, setSure] = createSignal(false)
  const change = async (part: object, said: string): Promise<boolean> => {
    setBusy(true)
    const done = await attempt(() => call('PATCH', `/manage/friends/${props.friend.id}`, part))
    await props.refresh()
    setBusy(false)
    if (done) toast(said)
    return done !== undefined
  }
  const rename = (event: SubmitEvent & { currentTarget: HTMLFormElement }): void => {
    event.preventDefault()
    const name = String(new FormData(event.currentTarget).get('name')).trim()
    if (name && name !== props.friend.name) void change({ name }, 'Name changed')
  }
  const limit = async (select: HTMLSelectElement): Promise<void> => {
    const done = await change({ deviceLimit: select.value === 'none' ? null : Number(select.value) }, 'Limit changed')
    if (!done) select.value = String(props.friend.deviceLimit ?? 'none')
  }
  const admin = async (box: HTMLInputElement): Promise<void> => {
    await change({ isAdmin: box.checked }, box.checked ? `${props.friend.name} can invite friends` : `${props.friend.name} can no longer invite`)
    box.checked = props.friend.isAdmin
  }
  const signOut = async (device: Device): Promise<void> => {
    if (await attempt(() => call('DELETE', `/manage/friends/${props.friend.id}/devices/${device.kind}/${encodeURIComponent(device.id)}`))) toast(`${device.name} is signed out`)
    refreshDevices()
  }
  const revoke = async (): Promise<void> => {
    setBusy(true)
    const done = await attempt(() => call('POST', `/manage/friends/${props.friend.id}/revoke`, {}))
    setBusy(false)
    if (!done) return
    toast(`${props.friend.name} no longer has access`)
    props.close()
    await props.refresh()
  }
  return (
    <>
      <form class="with-button" onSubmit={rename}>
        <label class="field"><span>Name</span><input class="input" name="name" required maxlength="50" autocomplete="off" value={props.friend.name} /></label>
        <button class="button" type="submit" disabled={busy()}>Save</button>
      </form>
      <Show when={!props.friend.isOwner && (user()?.isOwner || props.friend.deviceLimit !== null)}>
        <label class="field"><span>Devices at once</span>
          <select class="input" disabled={busy()} onChange={(event) => void limit(event.currentTarget)}>
            <For each={LIMITS}>{(count) => <option value={count} selected={props.friend.deviceLimit === count}>{count}</option>}</For>
            <Show when={user()?.isOwner}><option value="none" selected={props.friend.deviceLimit === null}>As many as they like</option></Show>
          </select>
        </label>
      </Show>
      <Show when={user()?.isOwner && !props.friend.isOwner}>
        <label class="switch"><span>Can invite friends<small>And manage the ones they invited</small></span><input type="checkbox" checked={props.friend.isAdmin} disabled={busy()} onChange={(event) => void admin(event.currentTarget)} /></label>
      </Show>
      <Recovery friend={props.friend} />
      <Show when={devices.value?.devices.length}>
        <div>
          <h3>Devices</h3>
          <div class="lines">
            <For each={devices.value?.devices}>
              {(device) => <DeviceLine device={device}><button class="button" type="button" aria-label={`Sign out ${device.name}`} onClick={() => void signOut(device)}>Sign out</button></DeviceLine>}
            </For>
          </div>
        </div>
      </Show>
      <Show when={!props.friend.isOwner}>
        <Show when={sure()} fallback={<div class="buttons"><button class="button danger" type="button" onClick={() => setSure(true)}>Remove from Strimi</button></div>}>
          <p>{props.friend.name} is signed out everywhere and needs a new invite to come back.</p>
          <div class="buttons">
            <button class="button danger" type="button" disabled={busy()} onClick={revoke}>Remove {props.friend.name}</button>
            <button class="button" type="button" onClick={() => setSure(false)}>Keep</button>
          </div>
        </Show>
      </Show>
    </>
  )
}

interface SignIn {
  id: number
  name: string | null
  at: number
  event: string
  ip: string | null
  country: string | null
  region: string | null
  city: string | null
  isp: string | null
}

const dayOf = (at: number): string => {
  const day = new Date(at * 1000)
  return [day.getFullYear(), String(day.getMonth() + 1).padStart(2, '0'), String(day.getDate()).padStart(2, '0')].join('-')
}
const timeOf = (at: number): string => new Date(at * 1000).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })

function SignIns(): JSX.Element {
  const newest = useApi<{ events: SignIn[] }>(() => '/manage/activity')
  const [older, setOlder] = createSignal<SignIn[]>([])
  const [ended, setEnded] = createSignal(false)
  const [busy, setBusy] = createSignal(false)
  const events = () => [...new Map([...(newest.value?.events ?? []), ...older()].map((event) => [event.id, event])).values()]
  const days = createMemo(() => {
    const found = new Map<string, SignIn[]>()
    for (const event of events()) found.set(dayOf(event.at), [...(found.get(dayOf(event.at)) ?? []), event])
    return [...found]
  })
  const more = async (): Promise<void> => {
    setBusy(true)
    const answer = await attempt(() => call<{ events: SignIn[] }>('GET', `/manage/activity?before=${events().at(-1)?.id}`))
    setBusy(false)
    if (!answer) return
    setOlder([...older(), ...answer.events])
    setEnded(answer.events.length === 0)
  }
  const place = (event: SignIn): string => [event.city ?? event.region, event.country].filter(Boolean).join(', ') || 'Place not known'
  return (
    <Show when={newest.value} fallback={newest.error ? <Failed text={newest.error} retry={newest.refresh} /> : <Waiting shape="rows" count={6} />}>
      <For each={days()} fallback={<Empty text="Nobody has signed in yet." />}>
        {([day, inDay]) => (
          <section class="section" aria-label={dayWords(day, today())}>
            <h2>{dayWords(day, today())}</h2>
            <div class="lines">
              <For each={inDay}>
                {(event) => (
                  <div class="line">
                    <span class="what">
                      <b>{event.name ?? 'Somebody'}</b>
                      <span>{eventWords(event.event)}</span>
                      <Show when={event.ip}><span>{place(event)} · {[event.isp, event.ip].filter(Boolean).join(' · ')}</span></Show>
                    </span>
                    <time class="dim small">{timeOf(event.at)}</time>
                  </div>
                )}
              </For>
            </div>
          </section>
        )}
      </For>
      <Show when={events().length >= 50 && !ended()}><button class="button" type="button" disabled={busy()} onClick={more}>Show older</button></Show>
    </Show>
  )
}
