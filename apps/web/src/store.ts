import { DEFAULT_PREFERENCES, keepOrder } from '@strimi/core'
import type { Preferences } from '@strimi/core'
import { createSignal } from 'solid-js'
import { createStore, reconcile } from 'solid-js/store'
import { api, ApiError } from './api.ts'
import type { ActivityRow, Capabilities, Title, User } from './api.ts'
import { toast } from './ui/toasts.tsx'

const LIVE_MS = 4_000

const [capabilities, setCapabilities] = createSignal<Capabilities>()
/** Undefined until the server has answered, then a person or nobody. */
const [user, setUser] = createSignal<User | null>()
const [failure, setFailure] = createSignal<string>()
const [titles, setTitles] = createStore<{ list: Title[]; loaded: boolean }>({ list: [], loaded: false })
const [activity, setActivity] = createStore<{ rows: ActivityRow[] }>({ rows: [] })
const [preferences, setPreferences] = createStore<Preferences>({ ...structuredClone(DEFAULT_PREFERENCES), theme: window.strimiTheme.saved() })

export { activity, capabilities, failure, preferences, titles, user }

export const titleOf = (id: string): Title | undefined => titles.list.find((title) => title.id === id)

export async function start(): Promise<void> {
  setFailure(undefined)
  try {
    const [can, session] = await Promise.all([api.capabilities(), api.session()])
    setCapabilities(can)
    if (!session.user && can.mode === 'demo') {
      await api.startDemo()
      session.user = (await api.session()).user
    }
    await enter(session.user)
  } catch (error) {
    setFailure(messageOf(error))
  }
}

async function enter(next: User | null): Promise<void> {
  if (next) {
    const [saved] = await Promise.all([api.preferences(), refreshActivity()])
    setPreferences(reconcile(saved))
  }
  setUser(next)
  if (next) await loadTitles()
}

async function loadTitles(): Promise<void> {
  const { titles: list } = await api.titles()
  setTitles({ list, loaded: true })
}

export async function signIn(code: string): Promise<void> {
  await api.signIn(code)
  const [can, session] = await Promise.all([api.capabilities(), api.session()])
  setCapabilities(can)
  await enter(session.user)
}

export async function signOut(everywhere: boolean): Promise<void> {
  await (everywhere ? api.signOutEverywhere() : api.signOut())
  forget()
}

function forget(): void {
  setUser(null)
  setTitles({ list: [], loaded: false })
  setActivity('rows', [])
}

/** Changes rows in place. A button somebody is about to press stays put. */
export async function refreshActivity(): Promise<void> {
  const { rows } = await api.activity()
  setActivity('rows', reconcile(keepOrder(activity.rows, rows), { key: 'key' }))
}

setInterval(() => {
  if (!user() || document.hidden) return
  refreshActivity().catch((error: unknown) => {
    // Signed out from another device. Anything else is tried again shortly.
    if (error instanceof ApiError && error.status === 401) forget()
  })
}, LIVE_MS)

let saving: ReturnType<typeof setTimeout> | undefined

export function changePreferences(change: (draft: Preferences) => Preferences): void {
  setPreferences(reconcile(change({ theme: preferences.theme, subtitles: { ...preferences.subtitles } })))
  clearTimeout(saving)
  if (!user()) return
  saving = setTimeout(() => {
    api.savePreferences({ theme: preferences.theme, subtitles: { ...preferences.subtitles } }).catch((error: unknown) => {
      toast(`That was not saved. ${messageOf(error)}`)
    })
  }, 350)
}

export const messageOf = (error: unknown): string =>
  error instanceof ApiError ? error.message : 'Something went wrong.'
