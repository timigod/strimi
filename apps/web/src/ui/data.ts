import { createEffect, createMemo, on, onCleanup, untrack } from 'solid-js'
import { createStore, reconcile } from 'solid-js/store'
import type { SetStoreFunction } from 'solid-js/store'
import { ApiError, call } from '../api.ts'
import { watching } from '../router.ts'
import { kept, messageOf } from '../store.ts'
import { toast } from './toasts.tsx'

interface Held<T> {
  value?: T
  error?: string | undefined
  status?: number | undefined
}
type Entry<T> = readonly [Held<T>, SetStoreFunction<Held<T>>]

export interface Answer<T> {
  readonly value: T | undefined
  /** Why there is nothing to show. A page that has something keeps showing it. */
  readonly error: string | undefined
  readonly status: number | undefined
  refresh: () => Promise<void>
  change: SetStoreFunction<Held<T>>
}

/**
 * What an address answers. A page somebody comes back to shows what it had at
 * once and then changes in place, so nothing jumps and focus stays put.
 */
export function useApi<T extends object>(path: () => string | undefined): Answer<T> {
  const entry = createMemo((): Entry<T> => {
    const known = kept.get(path() ?? '') as Entry<T> | undefined
    if (known) return known
    const made = createStore<Held<T>>({})
    const at = path()
    if (at) kept.set(at, made)
    return made
  })
  const refresh = async (): Promise<void> => {
    const at = untrack(path)
    const [held, change] = untrack(entry)
    if (!at) return
    try {
      const answer = await call<T>('GET', at)
      const next = held.value ? reconcile(answer, { key: null, merge: true }) : answer
      change({ error: undefined, status: undefined })
      change('value' as never, next as never)
    } catch (error) {
      change({ error: messageOf(error), status: error instanceof ApiError ? error.status : 0 } as Partial<Held<T>>)
    }
  }
  createEffect(on(path, () => void refresh()))
  return {
    get value() { return entry()[0].value },
    get error() { return entry()[0].value ? undefined : entry()[0].error },
    get status() { return entry()[0].status },
    refresh,
    change: ((...change: unknown[]) => (entry()[1] as (...all: unknown[]) => void)(...change)) as SetStoreFunction<Held<T>>,
  }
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
  createEffect(on(watching, (id, before) => {
    if (id || !before) return
    const timers = [400, 2_500].map((ms) => setTimeout(() => void run(), ms))
    onCleanup(() => timers.forEach(clearTimeout))
  }))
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
