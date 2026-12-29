/** Which page an address is, and which address a page has. */

export const TABS = {
  home: '/app',
  browse: '/app/browse',
  library: '/app/library',
  connect: '/app/connect',
  you: '/app/you',
} as const
export type Tab = keyof typeof TABS

export type Route =
  | { page: Tab | 'manage' | 'add-device' }
  /** A film or show by its number in the catalog, or by its place in the library. */
  | { page: 'title'; kind: 'movie' | 'tv' | 'item'; id: string }
  | { page: 'invite'; token: string }

const PLACES = { ...TABS, manage: '/app/manage', 'add-device': '/app/add-device' }
const TITLE = /^\/app\/title\/(?:(movie|tv)\/([1-9]\d{0,8})|(item)\/([\w-]{1,64}))$/
const INVITE = /^\/app\/invite\/([\w-]{1,128})$/
const WATCH = /^\/app\/watch\/([\w-]{1,64})\/?$/

export function routeAt(path: string): Route | undefined {
  const plain = path.replace(/\/$/, '')
  for (const [page, place] of Object.entries(PLACES)) if (place === plain) return { page: page as keyof typeof PLACES }
  const title = TITLE.exec(plain)
  if (title) return { page: 'title', kind: (title[1] ?? title[3]) as 'movie' | 'tv' | 'item', id: (title[2] ?? title[4]) as string }
  const invite = INVITE.exec(plain)
  return invite ? { page: 'invite', token: invite[1] as string } : undefined
}

/** What is playing on top of a page. */
export const watchedAt = (path: string): string | undefined => WATCH.exec(path)?.[1]

export function pathTo(route: Route): string {
  if (route.page === 'title') return `/app/title/${route.kind}/${route.id}`
  if (route.page === 'invite') return `/app/invite/${route.token}`
  return PLACES[route.page]
}

/** Which tab somebody is on. A title belongs to the tab it was opened from. */
export function tabOf(route: Route, before: Tab): Tab {
  if (route.page === 'title') return before
  if (route.page === 'manage') return 'you'
  return Object.hasOwn(TABS, route.page) ? (route.page as Tab) : 'home'
}

/** Keep the server's plain paths. Query and fragment belong only to real app destinations. */
export function safeNext(next: string | null): string | undefined {
  if (next === null || next.length > 512) return
  if (/^\/app(?:\/[\w-]{1,128})*$/.test(next)) return next
  const path = next.split(/[?#]/, 1)[0] as string
  if (watchedAt(path) || routeAt(path)?.page === 'title' || path === TABS.connect) return next
  return undefined
}

/** A TV can put its six digits in the fragment or in the query string. */
export function quickCode(hash: string, search: string): string | undefined {
  const found = /^#(?:\/quickconnect\?)?code=(\d{6})(?:&|$)/.exec(hash)
  return found?.[1] ?? /[?&]code=(\d{6})(?:&|$)/.exec(search)?.[1]
}
