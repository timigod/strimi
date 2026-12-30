import { useEffect, useState } from 'preact/hooks'
import { BINARY_MIB, REPO, SHELL_KIB } from './config.ts'
import { Install } from './Install.tsx'
import { Hero } from './scenes/Hero.tsx'
import { Icon, Mark } from './scenes/parts.tsx'
import type { IconName } from './scenes/parts.tsx'
import { Request } from './scenes/Request.tsx'
import { Share } from './scenes/Share.tsx'
import { Tv } from './scenes/Tv.tsx'

type Theme = 'dark' | 'light'
declare global {
  interface Window { strimiTheme?: { use: (theme: Theme, keep: boolean) => void } }
}

function Themes() {
  // The page is drawn before anybody's choice is known. `theme.js` has set the colors by then.
  const [theme, setTheme] = useState<Theme>()
  useEffect(() => setTheme(document.documentElement.dataset.theme === 'light' ? 'light' : 'dark'), [])
  const choose = (next: Theme): void => {
    window.strimiTheme?.use(next, true)
    setTheme(next)
  }
  return (
    <>
      <div class="themes" role="group" aria-label="Page theme">
        <button type="button" aria-pressed={theme === 'dark'} onClick={() => choose('dark')}><Icon name="moon" />Dark</button>
        <button type="button" aria-pressed={theme === 'light'} onClick={() => choose('light')}><Icon name="sun" />Light</button>
      </div>
      {/* On a phone, one button. The style sheet shows the theme it goes to. */}
      <button class="flip" type="button" aria-label="Switch theme" onClick={() => choose(theme === 'light' ? 'dark' : 'light')}><Icon name="sun" /><Icon name="moon" /></button>
    </>
  )
}

const PLACES = [['#share', 'Share'], ['#requests', 'All-in-one'], ['#watch', 'Every screen'], ['#install', 'Install']] as const

const WAYS: [string, string][] = [
  ['All-in-one', 'Handle requests, downloads, subtitles, and cleanup in one binary.'],
  ['Existing services', 'Keep Seerr, Radarr, and Sonarr, and track every request from Strimi.'],
  ['Playback only', 'Leave requests off and stream the Jellyfin library you already have.'],
]

const PLAYBACK: [IconName, string, string][] = [
  ['captions', 'Smart subtitles', 'Subtitles follow the audio language automatically. Styled anime subtitles in ASS and SSA keep their original fonts, layout, and colors, and plain subtitles scale across four sizes.'],
  ['again', 'Resume and Up Next', 'Pick up where you left off across phone, browser, and TV, with preview frames as you scrub and Up Next between episodes.'],
  ['diary', 'Watch diary', 'Keep track of the movies you finish, with Letterboxd CSV import and export.'],
  ['lock', 'Private streaming', 'Short-lived signed links keep your media server credentials off the browser.'],
]

const TVS: [IconName, string][] = [
  ['box', 'Apple TV'], ['connect', 'LG TV'], ['connect', 'Samsung TV'], ['stick', 'Google TV'], ['stick', 'Fire TV'],
  ['box', 'Roku'], ['console', 'Xbox'], ['phone', 'iPhone and iPad'], ['phone', 'Android phone'], ['laptop', 'Computer'],
]

export function App() {
  return (
    <>
      <header class="bounds bar">
        <a href="/" class="wordmark"><Mark />Strimi</a>
        <nav aria-label="On this page">{PLACES.map(([to, name]) => <a key={to} href={to}>{name}</a>)}</nav>
        <Themes />
        <a class="source" href={REPO}>GitHub</a>
      </header>
      <main>
        <section class="opening">
          <div class="bounds intro">
            <h1>Your own streaming service, in one <span class="whole">lightweight binary.</span></h1>
            <div>
              <p>Strimi sits in front of Jellyfin with passkey sign-in for friends, a fast browser player, guided TV setup, and optional built-in requests, downloads, subtitles, and disk cleanup. <span class="whole">Free and open source.</span></p>
              <div class="actions">
                <a class="button primary" href="#install">Host it yourself</a>
                <a class="button" href={REPO}>Read the source</a>
              </div>
            </div>
          </div>
          <Hero />
        </section>

        <section id="share" class="bounds">
          <div class="lead">
            <h2>Share your library, not a password.</h2>
            <div>
              <p>Send a friend a one-time invite link. They sign in with Face ID, Touch ID, or their device lock, with no password or server address to explain.</p>
              <p>Everyone gets their own Continue Watching and device limit. You can end their Strimi access anytime.</p>
            </div>
          </div>
          <Share />
        </section>

        <section id="requests" class="bounds">
          <div class="split">
            <div class="lead stacked">
              <h2>One binary instead of five services.</h2>
              <p>Replace separate request, TV, movie, subtitle, and disk cleanup apps with a single lightweight Rust binary. Friends request a show right in Strimi and start watching episode one while the rest of the season downloads behind it.</p>
              <p>Optional automation grabs missing subtitles and <a href="/install#disk-cleanup">previews disk cleanup</a> when space runs low, using only the sources you connect. Strimi includes none.</p>
            </div>
            <Request />
          </div>
          <ul class="facts three">
            {WAYS.map(([name, text]) => <li key={name}><h3>{name}</h3><p>{text}</p></li>)}
          </ul>
        </section>

        <section id="watch" class="bounds">
          <div class="lead">
            <h2><span class="whole">Fast in any browser.</span> <span class="whole">Guided setup</span> <span class="whole">on every TV.</span></h2>
            <div>
              <p>A {SHELL_KIB} KiB web app shell for phones and laptops, plus step-by-step setup for Apple TV, LG, Samsung, Google TV, Fire TV, Roku, and Xbox.</p>
              <p>Pair compatible TV apps with a six-digit Quick Connect code, or connect Infuse.</p>
            </div>
          </div>
          <Tv />
          <ul class="sets" aria-label="Step-by-step setup guides">
            {TVS.map(([icon, name]) => <li key={name}><Icon name={icon} />{name}</li>)}
          </ul>
          <ul class="facts four">
            {PLAYBACK.map(([icon, name, text]) => <li key={name}><Icon name={icon} /><h3>{name}</h3><p>{text}</p></li>)}
          </ul>
        </section>

        <section id="install" class="bounds">
          <div class="lead">
            <h2>Deploy with Docker <span class="whole">or a coding agent.</span></h2>
            <div>
              <p>One {BINARY_MIB} MiB Rust binary in a Docker container. You need Docker, a Jellyfin media server, and a domain name.</p>
            </div>
          </div>
          <Install />
        </section>
      </main>
      <footer>
        <div class="bounds">
          <p class="wordmark">Strimi</p>
          <nav aria-label="Strimi elsewhere">
            <a href="/install">Installation guide</a>
            <a href={REPO}>GitHub</a>
            <a href={`${REPO}/blob/main/bench/baselines/scorecard.json`}>Benchmarks</a>
            <a href={`${REPO}/blob/main/SECURITY.md`}>Security</a>
          </nav>
          <div class="legal">
            <p><a href="/licenses.txt">MIT and Apache 2.0</a></p>
            <p>Sample titles shown for demonstration. Zero tracking.</p>
          </div>
        </div>
      </footer>
    </>
  )
}
