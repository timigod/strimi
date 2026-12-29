import { createEffect, createMemo, createSignal, on, onCleanup, untrack } from 'solid-js'
import { ApiError, call } from '../api.ts'
import { watching } from '../router.ts'
import { kept, messageOf } from '../store.ts'
import { toast } from './toasts.tsx'

export interface Answer<T> {
  readonly value: T | undefined
  readonly error: string | undefined
  readonly status: number | undefined
  refresh: () => Promise<void>
}

const active = new Map<() => void, string>()

export function onInvalidate(key: string, refresh: () => void): void {
  active.set(refresh, key)
  onCleanup(() => active.delete(refresh))
}

/** Evict inactive pages and refresh those still on screen. */
export function invalidateKept(matches: (key: string) => boolean): void {
  for (const key of kept.keys()) if (matches(key)) kept.delete(key)
  for (const [refresh, key] of [...active]) if (matches(key)) refresh()
}

export const refreshDevices = (): void => invalidateKept((key) =>
  key.startsWith('/devices') || key.endsWith('/devices') || key === '/manage/activity')

const watchData = (key: string): boolean =>
  key === '/letterboxd/status' || key === '/home' || key === '/diary' || key === '/requests/activity' || key.startsWith('/titles/')
  || key.startsWith('/library/') || /^\/catalog\/(movie|tv)\//.test(key)

export const refreshTitles = (): void => invalidateKept((key) =>
  watchData(key) || key.startsWith('/catalog/') || key.startsWith('pages '))

const [watchSettlement, setWatchSettlement] = createSignal(0)

export function settleWatch(continuing: boolean): void {
  // Watching changes progress, while a Browse shelf keeps its position.
  invalidateKept(watchData)
  if (!continuing) setWatchSettlement((count) => count + 1)
}

/** Each response is a snapshot. A retained row never changes into a different item. */
export function useApi<T extends object>(path: () => string | undefined): Answer<T> {
  const address = createMemo(path)
  const [value, setValue] = createSignal<T>()
  const [failure, setFailure] = createSignal<{ message: string; status: number }>()
  let generation = 0
  let controller: AbortController | undefined
  const cancel = (): void => {
    generation += 1
    controller?.abort()
  }
  const answer: Answer<T> = {
    get value() { return value() },
    get error() { return value() ? undefined : failure()?.message },
    get status() { return failure()?.status },
    async refresh() {
      const at = untrack(address)
      if (!at || !active.has(answer.refresh)) return
      cancel()
      const mine = generation
      controller = new AbortController()
      try {
        const data = await call<T>('GET', at, undefined, false, controller.signal)
        if (mine !== generation) return
        kept.set(at, data)
        setFailure(undefined)
        setValue(() => data)
      } catch (error) {
        if (mine === generation) setFailure({ message: messageOf(error), status: error instanceof ApiError ? error.status : 0 })
      }
    },
  }
  createEffect(on(address, (at) => {
    setFailure(undefined)
    setValue(() => at ? kept.get(at) as T | undefined : undefined)
    if (!at) return
    onInvalidate(at, answer.refresh)
    void answer.refresh()
    onCleanup(cancel)
  }))
  return answer
}

/** Runs again while somebody looks, for things that move by themselves. */
export function every(ms: number, run: () => unknown, when: () => boolean = () => true): void {
  createEffect(() => {
    if (!when()) return
    const timer = setInterval(() => !document.hidden && !watching() && void run(), ms)
    onCleanup(() => clearInterval(timer))
  })
}

/** Once the player has closed, and the server has heard where it was. */
export function afterWatching(run: () => unknown): void {
  createEffect(on(watchSettlement, () => void run(), { defer: true }))
}

/** Does something and says so when it does not work. */
export async function attempt<T>(run: () => Promise<T>): Promise<T | undefined> {
  try {
    return await run()
  } catch (error) {
    toast(messageOf(error))
    return undefined
  }
}

export const today = (): string => {
  const now = new Date()
  return [now.getFullYear(), now.getMonth() + 1, now.getDate()].map((part) => String(part).padStart(2, '0')).join('-')
}
