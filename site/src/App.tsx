import { useEffect, useState } from 'preact/hooks'
import { REPO } from './config.ts'
import { Install } from './Install.tsx'
import { Hero } from './scenes/Hero.tsx'
import { Icon } from './scenes/parts.tsx'
import type { IconName } from './scenes/parts.tsx'
import { Request } from './scenes/Request.tsx'
import { Share } from './scenes/Share.tsx'
import { Tv } from './scenes/Tv.tsx'
import { Watch } from './scenes/Watch.tsx'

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

const PLACES = [['#watch', 'Watch'], ['#share', 'Share'], ['#request', 'Requests'], ['#tv', 'TV'], ['#install', 'Install']] as const

const WATCHING: [IconName, string, string][] = [
  ['again', 'Resume anywhere', 'Pick up where you left off across browser, phone, and TV.'],
  ['film', 'Built for series', 'Adaptive streaming, preview frames as you scrub, and an Up Next prompt between episodes.'],
  ['diary', 'Watch diary', 'Keep track of the movies you finish, with Letterboxd CSV import and export.'],
  ['lock', 'Private streaming', "Short-lived signed links keep your media server's credentials out of the browser."],
]

const WAYS: [string, string][] = [
  ['All-in-one', 'Replace separate request, download, subtitle, and cleanup tools with one binary.'],
  ['Existing services', 'Keep Seerr, Radarr, and Sonarr, and follow every request from Strimi.'],
  ['Playback only', 'Leave requests off and stream the library you already have.'],
]

const TVS: [IconName, string][] = [
  ['box', 'Apple TV'], ['connect', 'LG TV'], ['connect', 'Samsung TV'], ['stick', 'Google TV'], ['stick', 'Fire TV'],
  ['box', 'Roku'], ['console', 'Xbox'], ['phone', 'iPhone and iPad'], ['phone', 'Android phone'], ['laptop', 'Computer'],
]

export function App() {
  return (
    <>
      <header class="bounds bar">
        <a href="/" class="wordmark">Strimi</a>
        <nav aria-label="On this page">{PLACES.map(([to, name]) => <a key={to} href={to}>{name}</a>)}</nav>
        <Themes />
        <a class="source" href={REPO}>GitHub</a>
      </header>
      <main>
        <section class="opening">
          <div class="bounds intro">
            <h1>Your own <span class="whole">streaming service,</span> <span class="whole">for friends and family.</span></h1>
            <div>
              <p>Strimi turns your Jellyfin media server into a private cinema for the people you invite, with requests built in. One lightweight open source binary, zero tracking.</p>
              <div class="actions">
                <a class="button primary" href="#install">Host it yourself</a>
                <a class="button" href={REPO}>Read the source</a>
              </div>
            </div>
          </div>
          <Hero />
        </section>

        <section id="watch">
          <div class="bounds lead">
            <h2>Press play. <span class="whole">The subtitles follow.</span></h2>
            <div>
              <p>They change with the audio track on their own, so you can leave the settings alone.</p>
              <p>Styled anime subtitles in ASS and SSA keep their exact fonts, layout, and colors.</p>
            </div>
          </div>
          <Watch />
          <ul class="bounds facts four">
            {WATCHING.map(([icon, name, text]) => <li key={name}><Icon name={icon} /><h3>{name}</h3><p>{text}</p></li>)}
          </ul>
        </section>

        <section id="share" class="bounds">
          <div class="lead">
            <h2>Share your library, not a password.</h2>
            <div>
              <p>Send a friend a link that works once. They sign in with Face ID, Touch ID, or their device lock, with no password or server address to explain.</p>
              <p>Everyone gets their own Continue Watching and device limit. You can end their Strimi access anytime.</p>
            </div>
          </div>
          <Share />
        </section>

        <section id="request" class="bounds">
          <div class="split">
            <div class="lead stacked">
              <h2>Request a show. Watch episode one while the rest arrives.</h2>
              <p>Friends find a movie or show in Strimi, add it, and start watching as soon as the first episode lands.</p>
              <p>Optional automation fetches missing subtitles and <a href="/install#disk-cleanup">previews disk cleanup</a> when storage runs low. It uses only the sources you connect. Strimi includes none.</p>
            </div>
            <Request />
          </div>
          <ul class="facts three">
            {WAYS.map(([name, text]) => <li key={name}><h3>{name}</h3><p>{text}</p></li>)}
          </ul>
        </section>

        <section id="tv" class="bounds">
          <div class="lead">
            <h2>Put it on the big screen.</h2>
            <div>
              <p>Friends pick their TV or phone, and Strimi walks them through setup one step at a time.</p>
              <p>Pair a compatible app with a six-digit Quick Connect code, or connect Infuse.</p>
            </div>
          </div>
          <Tv />
          <ul class="sets" aria-label="Step-by-step setup guides">
            {TVS.map(([icon, name]) => <li key={name}><Icon name={icon} />{name}</li>)}
          </ul>
        </section>

        <section id="install" class="bounds">
          <div class="lead">
            <h2>Run Strimi on your own server.</h2>
            <div>
              <p>You need a Linux machine with Docker, a Jellyfin media server, and a domain name.</p>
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
