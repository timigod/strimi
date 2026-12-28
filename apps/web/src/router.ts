import { safePath } from '@strimi/core/way-out'
import type { WayOut } from '@strimi/core/way-out'
import { createSignal } from 'solid-js'

export type Page = 'home' | 'browse' | 'library' | 'connect' | 'you'

const PATHS: Record<Page, string> = {
  home: '/app',
  browse: '/app/browse',
  library: '/app/library',
  connect: '/app/connect',
  you: '/app/you',
}
const WATCH = /^\/app\/watch\/([\w-]{1,64})\/?$/

const pageAt = (path: string): Page | undefined =>
  (Object.keys(PATHS) as Page[]).find((page) => PATHS[page] === path.replace(/\/$/, ''))
const watchingAt = (path: string): string | undefined => WATCH.exec(path)?.[1]

const [page, setPage] = createSignal<Page>(pageAt(location.pathname) ?? 'home')
const [watching, setWatching] = createSignal(watchingAt(location.pathname))

/** The page under the player. Watching something does not change it. */
export { page, watching }

/** Set when the player was opened from inside the app, so Back can go back. */
let openedHere = false

function follow(): void {
  const next = pageAt(location.pathname)
  if (next) setPage(next)
  setWatching(watchingAt(location.pathname))
}
addEventListener('popstate', follow)

export const pathOf = (target: Page): string => PATHS[target]

export function go(target: Page): void {
  if (location.pathname !== PATHS[target]) history.pushState(null, '', PATHS[target])
  follow()
}

export function watch(itemId: string): void {
  openedHere = true
  history.pushState(null, '', `/app/watch/${itemId}`)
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
  history.replaceState(null, '', PATHS[page()])
  follow()
}

/** Lets links work as links, with a new tab or a modifier key left alone. */
export function onLinkClick(event: MouseEvent, target: Page): void {
  if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return
  event.preventDefault()
  go(target)
}
