import { DEFAULT_PREFERENCES } from '@strimi/core/subtitles'
import type { Preferences } from '@strimi/core/subtitles'
import { createSignal } from 'solid-js'
import { api, ApiError, call } from './api.ts'
import type { ActivityRow, Capabilities, User } from './api.ts'
import { toast } from './ui/toasts.tsx'

export const [recovered, setRecovered] = createSignal(false)

const LIVE_MS = 4_000

const [capabilities, setCapabilities] = createSignal<Capabilities>()
/** Undefined until the server has answered, then a person or nobody. */
const [user, setUser] = createSignal<User | null>()
const [failure, setFailure] = createSignal<string>()
const [activity, setActivity] = createSignal<ActivityRow[]>([])
const [preferences, setPreferences] = createSignal<Preferences>({ ...structuredClone(DEFAULT_PREFERENCES), theme: window.strimiTheme.saved() })

export { activity, capabilities, failure, preferences, setUser, user }

const names = new Map<string, string>()
export const nameTitle = (id: string, title: string): void => void names.set(id, title)
/** What the page that opened the player called it. The player asks for the rest. */
export const titleOf = (id: string): { title: string } | undefined => {
  const title = names.get(id)
  return title === undefined ? undefined : { title }
}

/** Answers a page has kept. Nobody sees the ones of the person before them. */
export const kept = new Map<string, unknown>()

export async function start(): Promise<void> {
  setFailure(undefined)
  try {
    const [can, session] = await Promise.all([
      api.capabilities().then((can) => {
        setCapabilities(can)
        return can
      }),
      api.session().then((session) => {
        if (session.user) enter(session.user)
        return session
      }),
    ])
    if (session.user) return
    if (can.mode === 'demo') {
      await call('POST', '/session/demo')
      session.user = (await api.session()).user
    }
    enter(session.user)
  } catch (error) {
    setFailure(messageOf(error))
  }
}

let preferenceVersion = 0
function enter(next: User | null): void {
  setUser(next)
  if (next) {
    const version = ++preferenceVersion
    void api.preferences().then((saved) => {
      if (version === preferenceVersion) setPreferences({ ...DEFAULT_PREFERENCES, ...saved })
    }).catch(() => undefined)
    void refreshActivity().catch(() => undefined)
    // Days in the diary are days where this person is.
    const { timeZone } = Intl.DateTimeFormat().resolvedOptions()
    if (timeZone && timeZone !== next.timezone) call('PATCH', '/me/timezone', { timezone: timeZone }).catch(() => undefined)
  }
}

/** Once the server has let somebody in, by whichever way. */
export async function signedIn(): Promise<void> {
  const [can, session] = await Promise.all([api.capabilities(), api.session()])
  setCapabilities(can)
  enter(session.user)
}

export function forget(): void {
  setRecovered(false)
  kept.clear()
  setActivity([])
  names.clear()
  clearTimeout(saving)
  preferenceVersion += 1
  activityVersion += 1
  setUser(null)
}

let activityVersion = 0
export async function refreshActivity(): Promise<void> {
  const version = ++activityVersion
  const { rows } = await api.activity()
  if (version !== activityVersion || !user()) return
  setActivity(rows)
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
  preferenceVersion += 1
  setPreferences((current) => ({ ...current, ...change(current) }))
  clearTimeout(saving)
  if (!user()) return
  saving = setTimeout(() => {
    api.savePreferences(preferences()).catch((error: unknown) => {
      toast(`That was not saved. ${messageOf(error)}`)
    })
  }, 350)
}

export const messageOf = (error: unknown): string =>
  error instanceof ApiError ? error.message : 'Something went wrong.'

/** What the page calls itself, once that is known. Titles do. */
export const [heading, setHeading] = createSignal<string>()
