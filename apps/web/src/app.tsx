import { createEffect, createMemo, createSignal, ErrorBoundary, For, lazy, Match, on, onCleanup, onMount, Show, Suspense, Switch } from 'solid-js'
import type { Component, JSX } from 'solid-js'
import { Dynamic } from 'solid-js/web'
import type { Tab } from '@strimi/core/routes'
import { pathTo } from '@strimi/core/routes'
import SignIn from './pages/sign-in.tsx'
import { back, destination, land, onLinkClick, signInAtCurrentPage, placeKey, places, query, route, tab, watching } from './router.ts'
import { capabilities, failure, heading, preferences, recovered, start, user } from './store.ts'
import * as icons from './ui/shell-icons.tsx'
import { ToastViewport } from './ui/toasts.tsx'
import { keyboardOpen } from './viewport.ts'

/** Pages arrive when they are first needed, or when there is nothing else to do. */
const CODE = {
  home: () => import('./pages/home.tsx'),
  title: () => import('./pages/title.tsx'),
  browse: () => import('./pages/browse.tsx'),
  library: () => import('./pages/library.tsx'),
  connect: () => import('./pages/connect.tsx'),
  you: () => import('./pages/you.tsx'),
  manage: () => import('./pages/manage.tsx'),
  invite: () => import('./pages/invite.tsx'),
  'add-device': () => import('./pages/add-device.tsx'),
}
const TheatreHost = lazy(() => import('./theatre/theatre-host.tsx'))
const PAGES: Record<string, Component> = Object.fromEntries(Object.entries(CODE).map(([name, load]) => [name, lazy(load)]))
const SavePasskey = lazy(() => import('./ui/save-passkey.tsx'))
const Finished = lazy(() => import('./ui/finished.tsx'))

const TABS: [Tab, string, Component][] = [
  ['home', 'Home', icons.Home],
  ['browse', 'Browse', icons.Browse],
  ['library', 'Library', icons.Library],
  ['connect', 'Connect', icons.Connect],
  ['you', 'You', icons.You],
]
const tabs = () => TABS.filter(([name]) => name !== 'connect' || capabilities()?.connect.available)


const isTab = () => TABS.some(([name]) => name === route().page)
/** Pages that let somebody in, so they are for people who are not signed in. */
const isEntry = () => route().page === 'invite' || route().page === 'add-device'

function Links(): JSX.Element {
  return (
    <For each={tabs()}>
      {([name, label, Icon]) => (
        <a href={pathTo({ page: name })} aria-current={tab() === name ? 'page' : undefined} onClick={(event) => onLinkClick(event, { page: name })}>
          <Icon />
          <span>{label}</span>
        </a>
      )}
    </For>
  )
}

export function App(): JSX.Element {
  let scroller!: HTMLElement
  const [scrolled, setScrolled] = createSignal(false)
  const inside = () => Boolean(user()) && !isEntry()
  const hasWatched = createMemo<boolean>((before) => before || watching() !== undefined, false)
  // Expiry can sign somebody out while a filtered shelf is still open.
  createEffect(on(user, (next, before) => {
    if (before && next === null && route().page === 'browse') land('/app')
  }))
  createEffect(() => {
    if (user() === null && !watching() && (route().page === 'title' || route().page === 'connect')) signInAtCurrentPage()
  })
  followTheme()
  rememberScroll(() => scroller)
  onMount(() => {
    scroller.addEventListener('scroll', () => setScrolled(scroller.scrollTop > 24), { passive: true })
  })
  createEffect(() => {
    const name = heading() ?? (inside() && tab() !== 'home' ? TABS.find(([one]) => one === tab())?.[1] : undefined)
    if (!watching()) document.title = name ? `${name} | Strimi` : 'Strimi'
  })
  createEffect(() => {
    if (!user()) return
    if (location.pathname === '/app' && new URLSearchParams(location.search).has('next')) land(destination())
    // The rest of the app, while somebody looks at the first page.
    if ((navigator as Navigator & { connection?: { saveData?: boolean } }).connection?.saveData) return
    const warm = setTimeout(() => Object.values(CODE).slice(0, 6).forEach((load) => void load().catch(() => undefined)), 1_500)
    onCleanup(() => clearTimeout(warm))
  })
  return (
    <>
      <div class="app-shell" data-keyboard={keyboardOpen() ? 'open' : 'closed'} data-scrolled={scrolled()} data-page={inside() ? route().page : 'entry'} inert={watching() !== undefined}>
        <header class="app-topbar">
          <Show when={inside() && !isTab()}>
            <button class="round" type="button" aria-label="Back" onClick={back}><icons.Back /></button>
          </Show>
          <a class="wordmark" href="/app" aria-label="Strimi" onClick={(event) => onLinkClick(event, { page: 'home' })}>
            <icons.Mark />
            Strimi
          </a>
          <Show when={heading()}>{(name) => <p class="bar-title" aria-hidden="true">{name()}</p>}</Show>
          <Show when={inside()}>
            <nav class="links" aria-label="Main">
              <Links />
            </nav>
          </Show>
        </header>
        <main class="app-scroll" ref={scroller}>
          <ErrorBoundary fallback={<Problem name="This page did not load" retry={() => location.reload()} />}>
            <Suspense>
              <Switch>
                <Match when={failure()}>{(text) => <Problem name="Not connected" text={text()} retry={() => void start()} />}</Match>
                <Match when={isEntry() && user() !== undefined}>
                  <Dynamic component={PAGES[route().page]} />
                </Match>
                <Match when={user() === null && !watching()}>
                  <SignIn />
                </Match>
                <Match when={user()}>
                  <Show when={placeOfPage()} keyed>
                    <Dynamic component={PAGES[route().page]} />
                  </Show>
                </Match>
              </Switch>
            </Suspense>
          </ErrorBoundary>
        </main>
        <Show when={inside()}>
          <nav class="app-tabbar" aria-label="Main">
            <Links />
          </nav>
        </Show>
      </div>
      <Show when={inside() && recovered() && !watching() && route().page !== 'you'}>
        <Suspense><SavePasskey prompt /></Suspense>
      </Show>
      {/* Keep the video mounted while its controls load, even on a direct watch link. */}
      <Show when={user() || hasWatched()}><TheatreHost /></Show>
      <Show when={user() && hasWatched()}><Suspense><Finished /></Suspense></Show>
      <ToastViewport />
    </>
  )
}

/** Another title is another page, so it starts anew. Another tab of a page does not. */
const placeOfPage = () => pathTo(route())

function Problem(props: { name: string; text?: string; retry: () => void }): JSX.Element {
  return (
    <div class="problem">
      <h1>{props.name}</h1>
      <Show when={props.text}>{(text) => <p>{text()}</p>}</Show>
      <button class="button primary" type="button" onClick={() => props.retry()}>Try again</button>
    </div>
  )
}

/**
 * Each page comes back to where it was left, once it is long enough again. On a
 * busy machine that takes more time, or more frames. Somebody who scrolls or
 * presses a key meanwhile is left alone. The player never touches this.
 */
function rememberScroll(scroller: () => HTMLElement): void {
  const key = () => pathTo(route()) + query()
  createEffect(
    on(key, (_, before) => {
      const element = scroller()
      const wanted = before === undefined ? 0 : (places.get(placeKey()) ?? 0)
      const until = performance.now() + 1_500
      let tries = 0
      let frame = 0
      const restore = (): void => {
        element.scrollTop = wanted
        if (element.scrollTop < wanted - 1 && ((tries += 1) < 90 || performance.now() < until)) frame = requestAnimationFrame(restore)
      }
      restore()
      const save = (): void => void places.set(placeKey(), element.scrollTop)
      const stop = (): void => cancelAnimationFrame(frame)
      element.addEventListener('scroll', save, { passive: true })
      const theirs = ['pointerdown', 'wheel', 'keydown']
      theirs.forEach((name) => element.addEventListener(name, stop, { passive: true }))
      onCleanup(() => {
        stop()
        element.removeEventListener('scroll', save)
        theirs.forEach((name) => element.removeEventListener(name, stop))
      })
    }),
  )
}

function followTheme(): void {
  const light = matchMedia('(prefers-color-scheme: light)')
  light.addEventListener('change', () => window.strimiTheme.use(preferences().theme))
  createEffect(() => window.strimiTheme.use(preferences().theme))
}
