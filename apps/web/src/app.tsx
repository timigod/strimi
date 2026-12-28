import { createEffect, createSignal, For, Match, on, onCleanup, Show, Switch } from 'solid-js'
import type { Component, JSX } from 'solid-js'
import { Browse } from './pages/browse.tsx'
import { Connect } from './pages/connect.tsx'
import { Home } from './pages/home.tsx'
import { Library } from './pages/library.tsx'
import { SignIn } from './pages/sign-in.tsx'
import { You } from './pages/you.tsx'
import { go, onLinkClick, page, pathOf, watching } from './router.ts'
import type { Page } from './router.ts'
import { failure, preferences, start, user } from './store.ts'
import { TheatreHost } from './theatre/theatre-host.tsx'
import * as icons from './ui/icons.tsx'
import { ToastViewport } from './ui/toasts.tsx'
import { keyboardOpen } from './viewport.ts'

const PAGES: [Page, string, Component, Component][] = [
  ['home', 'Home', Home, icons.Home],
  ['browse', 'Browse', Browse, icons.Browse],
  ['library', 'Library', Library, icons.Library],
  ['connect', 'Connect', Connect, icons.Connect],
  ['you', 'You', You, icons.You],
]

function Links(): JSX.Element {
  return (
    <For each={PAGES}>
      {([name, label, , Icon]) => (
        <a href={pathOf(name)} aria-current={page() === name ? 'page' : undefined} onClick={(event) => onLinkClick(event, name)}>
          <Icon />
          {label}
        </a>
      )}
    </For>
  )
}

export function App(): JSX.Element {
  let scroller!: HTMLElement
  followTheme()
  rememberScroll(() => scroller)
  createEffect(() => {
    if (!watching()) document.title = page() === 'home' ? 'Strimi' : `${PAGES.find(([name]) => name === page())?.[1]} | Strimi`
  })
  return (
    <>
      <div class="app-shell" data-keyboard={keyboardOpen() ? 'open' : 'closed'} inert={watching() !== undefined}>
        <header class="app-topbar">
          <a class="wordmark" href={pathOf('home')} onClick={(event) => onLinkClick(event, 'home')}>
            <icons.Play />
            Strimi
          </a>
          <nav class="links" aria-label="Main">
            <Links />
          </nav>
        </header>
        <main class="app-scroll" ref={scroller}>
          <Switch>
            <Match when={failure()}>{(text) => <Unreachable text={text()} />}</Match>
            <Match when={user() === null}>
              <SignIn />
            </Match>
            <Match when={user()}>
              <For each={PAGES}>
                {([name, , Body]) => (
                  <Show when={page() === name}>
                    <Body />
                  </Show>
                )}
              </For>
            </Match>
          </Switch>
        </main>
        <nav class="app-tabbar" aria-label="Main">
          <Links />
        </nav>
      </div>
      <TheatreHost />
      <ToastViewport />
    </>
  )
}

function Unreachable(props: { text: string }): JSX.Element {
  return (
    <div class="page narrow">
      <div class="card">
        <h1>Not connected</h1>
        <p class="dim">{props.text}</p>
        <div class="buttons">
          <button class="button primary" type="button" onClick={() => void start()}>Try again</button>
          <button class="button" type="button" onClick={() => go('home')}>Home</button>
        </div>
      </div>
    </div>
  )
}

/** Each page comes back to where it was left. The player never touches this. */
function rememberScroll(scroller: () => HTMLElement): void {
  const places = new Map<Page, number>()
  createEffect(
    on(page, (next, before) => {
      if (before) scroller().scrollTop = places.get(next) ?? 0
      const save = (): void => void places.set(next, scroller().scrollTop)
      scroller().addEventListener('scroll', save, { passive: true })
      onCleanup(() => scroller().removeEventListener('scroll', save))
    }),
  )
}

function followTheme(): void {
  const light = matchMedia('(prefers-color-scheme: light)')
  const [deviceIsLight, setDeviceIsLight] = createSignal(light.matches)
  light.addEventListener('change', () => setDeviceIsLight(light.matches))
  createEffect(() => {
    const theme = preferences.theme === 'system' ? (deviceIsLight() ? 'light' : 'dark') : preferences.theme
    document.documentElement.dataset['theme'] = theme
    const background = theme === 'light' ? '#f6f3ee' : '#000000'
    document.querySelector('meta[name="theme-color"]')?.setAttribute('content', background)
  })
}
