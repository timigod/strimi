import scorecard from '../../bench/baselines/scorecard.json'
import { useEffect, useState } from 'preact/hooks'
import { REPO } from './config.ts'
import { Install } from './Install.tsx'
import { Disk } from './scenes/Disk.tsx'
import { Hero } from './scenes/Hero.tsx'
import { Icon } from './scenes/parts.tsx'
import type { IconName } from './scenes/parts.tsx'
import { Request } from './scenes/Request.tsx'
import { AddedBy, FiveDevices, QuietLink, Share } from './scenes/Share.tsx'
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

const PLACES = [['#watch', 'Watch'], ['#share', 'Share'], ['#request', 'Request'], ['#tv', 'TV'], ['#install', 'Install']] as const

const WATCHING: [IconName, string, string][] = [
  ['again', 'Resume watching', 'Pick up from saved progress on your media account. TV resume depends on the app saving progress to your media server.'],
  ['film', 'Up Next', 'Strimi uses credit markers to time the next episode prompt. It can miss short post-credits scenes.'],
  ['diary', 'Watch diary', 'Strimi logs finished movies it can match to a TMDB ID. Import and export your diary as a Letterboxd CSV.'],
  ['lock', 'Browser streams stay private', 'Browsers receive short-lived signed URLs; your internal media address and API key stay on the server. Optional TV sign-in uses its own public host.'],
]

const WAYS: [string, string][] = [
  ['Built-in requests and downloads', 'Strimi can handle requests, downloads, subtitles, and disk cleanup in one installation. Connect your own sources. Strimi includes none.'],
  ['Use your existing services', 'Connect your current request and download services. Strimi shows progress, retries, cancellations, and removals in one place.'],
  ['Playback only', 'Use Tell me on missing catalog titles for arrival alerts. Add to Strimi requires Seerr or built-in requests.'],
]

const TVS: [IconName, string][] = [
  ['box', 'Apple TV'], ['connect', 'LG TV'], ['connect', 'Samsung TV'], ['stick', 'Chromecast or Google TV'], ['stick', 'Fire TV'],
  ['box', 'Roku'], ['console', 'Xbox'], ['phone', 'iPhone or iPad'], ['phone', 'Android phone'], ['laptop', 'Computer'],
]

/** The project's benchmark writes every number shown here. */
const { measuredOn, server, shellGzipBytes } = scorecard
const NUMBERS: [string, string][] = [
  [`${(shellGzipBytes.total / 1024).toFixed(1)} KiB`, 'Signed-out app shell (gzipped, excluding fonts)'],
  [`${server.binaryMiB} MiB`, 'Single binary (with web app)'],
  [`${server.idleRssMiB} MiB`, 'Idle memory'],
  [`${Math.round(server.coldStartMs.median)} ms`, 'Median cold start'],
  [`${server.revokeToRefusalMs} ms`, 'Access revocation to first refused segment request'],
]
const MEASURED = new Date(measuredOn.date).toLocaleDateString('en-US', { day: 'numeric', month: 'long', year: 'numeric', timeZone: 'UTC' })

export function App() {
  return (
    <>
      <header class="bounds bar">
        <a href="/" class="wordmark" >Strimi</a>
        <nav aria-label="On this page">{PLACES.map(([to, name]) => <a key={to} href={to}>{name}</a>)}</nav>
        <Themes />
        <a class="source" href={REPO}>GitHub</a>
      </header>
      <main>
        <section class="opening">
          <div class="bounds intro">
            <h1>Stream your movies and shows from your own server.</h1>
            <div>
              <p>Strimi runs in front of your existing Jellyfin media server. Watch in a browser or a TV app, and invite friends to your library. Free and open source.</p>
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
            <h2>Automatic subtitles that match your audio.</h2>
            <div>
              <p>For audio in another language, Strimi turns on English subtitles when available. For English audio, only forced signs appear. If Strimi cannot identify the audio language, subtitles stay off.</p>
              <p>Styled subtitles preserve their fonts, positioning, and colors.</p>
            </div>
          </div>
          <Watch />
          <ul class="bounds facts four">
            {WATCHING.map(([icon, name, text]) => <li key={name}><Icon name={icon} /><h3>{name}</h3><p>{text}</p></li>)}
          </ul>
        </section>

        <section id="share" class="bounds">
          <div class="lead">
            <h2>Invite friends with a one-time link.</h2>
            <div>
              <p>Choose 1, 7, or 30 days for the invite. Friends sign in with a passkey using their face, fingerprint, or screen lock.</p>
              <p>Remove a friend to end their Strimi sessions immediately. To cut off direct TV access, remove manually linked accounts and TV logins on the media server. If Strimi created the account, direct access can continue until removal finishes.</p>
            </div>
          </div>
          <Share />
          <ul class="tiles">
            <AddedBy />
            <QuietLink />
            <FiveDevices />
          </ul>
        </section>

        <section id="request" class="bounds">
          <div class="split">
            <div class="lead stacked">
              <h2>Request a title and watch episodes as they arrive.</h2>
              <p>With requests enabled, search for a movie or show and add it to your library. Start watching each episode as soon as it is ready.</p>
              <p>With built-in downloads enabled, Strimi prepares the next season after you watch most of the current one.</p>
              <p>Friends can queue up to five unwatched requests at a time by default.</p>
            </div>
            <Request />
          </div>
          <div class="split turned" id="disk">
            <div class="lead stacked">
              <h2>Automatic disk cleanup.</h2>
              <p>Cleanup starts in preview mode. Above 80% disk usage, Strimi plans deletions to get back to 70% if possible.</p>
              <p>After the grace period, Strimi can remove finished and unwatched movies and seasons. A season counts as finished when everyone who started it has finished it, even if someone else never started. Favorites, pinned titles, and active playback are protected.</p>
              <p>Try pinning a title in the demo. In Strimi, <a href="/install#pin-a-title">pin titles through the private admin API</a>.</p>
            </div>
            <Disk />
          </div>
          <ul class="facts three">
            {WAYS.map(([name, text]) => <li key={name}><h3>{name}</h3><p>{text}</p></li>)}
          </ul>
        </section>

        <section id="tv" class="bounds">
          <div class="lead">
            <h2>Connect a TV.</h2>
            <div>
              <p>Strimi helps you choose an app. Compatible apps show a six-digit Quick Connect code. Enter it in Strimi. Apps like Infuse use a username and password instead.</p>
              <p>For Samsung TVs made before 2021 or TVs without a compatible app, use a streaming stick.</p>
            </div>
          </div>
          <Tv />
          <ul class="sets" aria-label="Step-by-step TV guides">
            {TVS.map(([icon, name]) => <li key={name}><Icon name={icon} />{name}</li>)}
          </ul>
        </section>

        <section id="install" class="bounds">
          <div class="lead">
            <h2>Run Strimi on your own server.</h2>
            <div>
              <p>You need Docker Compose, curl, OpenSSL, a running Jellyfin server, and a domain pointing to your host. Open ports 80 and 443 for Caddy.</p>
            </div>
          </div>
          <Install />
          <div class="receipt" id="measured">
            <h3>Benchmarks</h3>
            <dl>{NUMBERS.map(([number, text]) => <div key={text}><dt>{number}</dt><dd>{text}</dd></div>)}</dl>
            <p>Benchmarked on {MEASURED} on a Linux server with {measuredOn.threads} threads. <a href={`${REPO}/blob/main/bench/baselines/scorecard.json`}>See the full scorecard</a></p>
          </div>
        </section>
      </main>
      <footer>
        <div class="bounds">
          <p class="wordmark">Strimi</p>
          <nav aria-label="Strimi elsewhere">
            <a href="/install">Installation guide</a>
            <a href={REPO}>Source code</a>
            <a href={`${REPO}/issues`}>Report a problem</a>
            <a href="/licenses.txt">Licenses</a>
          </nav>
          <div class="legal">
            <p>Dual-licensed under MIT and Apache 2.0.</p>
            <p>Sample titles shown for demonstration. Zero <span class="whole">third-party</span> scripts or tracking.</p>
          </div>
        </div>
      </footer>
    </>
  )
}
