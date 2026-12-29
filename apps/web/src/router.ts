import { pathTo, quickCode, routeAt, safeNext, tabOf, watchedAt } from '@strimi/core/routes'
import type { Route, Tab } from '@strimi/core/routes'
import { safePath } from '@strimi/core/way-out'
import type { WayOut } from '@strimi/core/way-out'
import { batch, createSignal } from 'solid-js'
import { toast } from './ui/toasts.tsx'
import { nameTitle } from './store.ts'

const HOME: Route = { page: 'home' }
const initialCode = quickCode(location.hash, location.pathname === '/app/connect' ? '' : location.search)
if (initialCode) history.replaceState(null, '', `/app/connect?code=${initialCode}`)
const sameRoute = (one: Route, other: Route): boolean => pathTo(one) === pathTo(other)

const [route, setRoute] = createSignal<Route>(routeAt(location.pathname) ?? HOME, { equals: sameRoute })
const [query, setQuery] = createSignal(routeAt(location.pathname) ? location.search : '')
const [tab, setTab] = createSignal<Tab>(tabOf(route(), 'home'))
const [watching, setWatching] = createSignal(watchedAt(location.pathname))
export const destination = () => safeNext(new URLSearchParams(location.search).get('next')) ?? '/app'

export interface WatchContext { mediaType: 'movie' | 'tv'; tmdbId: number; seasonNumber?: number; episodeNumber?: number }
export const watchContext = (): WatchContext | undefined => history.state?.media

/** The page under the player. Watching something does not change it. */
export { query, route, tab, watching }

/** Where each page was left. A title that is opened again starts at the top. */
export const places = new Map<string, number>()
export const placeKey = (): string => pathTo(route()) + query()

/** The page that Back just left, so focus can return to what opened it. */
export let leftBehind = ''

/** Set when the player was opened from inside the app, so Back can go back. */
let openedHere = false
/** How many pages back this one can go without leaving the app. */
const depth = (): number => (history.state as { depth?: number } | null)?.depth ?? 0

function follow(): void {
  const next = routeAt(location.pathname)
  batch(() => {
    if (next) {
      setQuery(location.search)
      setRoute(next)
      setTab(tabOf(next, tab()))
    }
    setWatching(watchedAt(location.pathname))
  })
  if (!watching()) openedHere = false
}
addEventListener('popstate', () => {
  leftBehind = pathTo(route())
  follow()
})
addEventListener('hashchange', () => {
  const code = quickCode(location.hash, location.search)
  if (code) land(`/app/connect?code=${code}`)
})

export function go(target: Route, search = ''): void {
  const path = pathTo(target) + search
  if (path === location.pathname + location.search) return
  if (target.page === 'title') places.delete(path)
  history.pushState({ depth: depth() + 1 }, '', path)
  follow()
}

/** Goes somewhere for good. Back does not return to a page that let somebody in. */
export function land(path: string): void {
  history.replaceState(null, '', path)
  // A direct watch link has no page behind it. Leave the sign-in address behind.
  if (watchedAt(location.pathname)) {
    setRoute(HOME)
    setTab('home')
    setQuery('')
  }
  follow()
}

// An alert that was tapped while Strimi was open.
navigator.serviceWorker?.addEventListener('message', ({ data }: MessageEvent<{ open?: string }>) => {
  if (!data?.open) return
  const { pathname, search, origin } = new URL(data.open, location.origin)
  if (origin !== location.origin || !routeAt(pathname)) return
  const open = (): void => {
    if (watching()) showPage()
    history.pushState({ depth: depth() + 1 }, '', pathname + search)
    follow()
  }
  if (watching()) toast('Ready to watch', { label: 'Open', run: open })
  else open()
})

/** Changes what a page shows without another step for Back to undo. */
export function setSearch(search: string): void {
  history.replaceState(history.state, '', location.pathname + search)
  follow()
}

/** Back to the page before this one, or to the tab when there was none. */
export function back(): void {
  if (depth() > 0) return history.back()
  history.replaceState(null, '', pathTo({ page: tab() }))
  follow()
}

export function watch(itemId: string, name?: string, context?: WatchContext): void {
  if (name) nameTitle(itemId, name)
  openedHere = true
  history.pushState({ media: context }, '', `/app/watch/${itemId}`)
  follow()
}

/** Continue on the same player history entry, keeping its original way back. */
export function replaceWatching(itemId: string, name?: string, context?: WatchContext): void {
  if (name) nameTitle(itemId, name)
  history.replaceState({ media: context }, '', `/app/watch/${itemId}${location.search}`)
  follow()
}

/** A way out that the program which opened the player put in its address. */
export const wayOut = (name: 'back' | 'fallback', start: WayOut): string | undefined =>
  safePath(new URLSearchParams(location.search).get(name), start)

export function leaveWatching(): void {
  if (openedHere) {
    openedHere = false
    history.back()
    return
  }
  const back = wayOut('back', '/app')
  if (back) location.assign(back)
  else showPage()
}

/** Puts the player away and shows the page under it. */
export function showPage(): void {
  openedHere = false
  history.replaceState(null, '', pathTo(route()) + query())
  follow()
}

/** Move an unsigned viewer to the entry screen without losing the intended page. */
export function signInAtCurrentPage(): void {
  const target = safeNext(location.pathname + location.search + location.hash)
  land(target ? `/app?next=${encodeURIComponent(target)}` : '/app')
}

/** Lets links work as links, with a new tab or a modifier key left alone. */
export function onLinkClick(event: MouseEvent, target: Route, search?: string): void {
  if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return
  event.preventDefault()
  go(target, search)
}
