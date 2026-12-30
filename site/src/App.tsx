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
  ['again', 'Resume on any screen', 'Pause on the TV and pick up at the exact second in your browser.'],
  ['film', 'Post-credits protection', 'Offers the next episode at the credits, and waits if there is a post-credits scene.'],
  ['diary', 'Watch diary', 'Strimi records every movie you finish. Import and export your diary as a Letterboxd CSV.'],
  ['lock', 'Your media server stays private', 'Browsers receive short-lived signed URLs. Your media server address and API key stay on the server.'],
]

const WAYS: [string, string][] = [
  ['Built-in requests and downloads', 'Strimi can handle requests, downloads, subtitles, and disk cleanup in one installation. Connect your own sources. Strimi includes none.'],
  ['Use your existing services', 'Connect your current request and download services. Strimi shows progress, retries, cancellations, and removals in one place.'],
  ['Playback only', 'Skip requests and downloads altogether. Strimi plays your existing library and tracks what friends want until each title appears.'],
]

const TVS: [IconName, string][] = [
  ['box', 'Apple TV'], ['connect', 'LG TV'], ['connect', 'Samsung TV'], ['stick', 'Chromecast or Google TV'], ['stick', 'Fire TV'],
  ['box', 'Roku'], ['console', 'Xbox'], ['phone', 'iPhone or iPad'], ['phone', 'Android phone'], ['laptop', 'Computer'],
]

/** The project's benchmark writes every number shown here. */
const { measuredOn, server, shellGzipBytes } = scorecard
const NUMBERS: [string, string][] = [
  [`${(shellGzipBytes.total / 1024).toFixed(1)} KiB`, 'First visit (gzipped)'],
  [`${server.binaryMiB} MiB`, 'Single binary (with web app)'],
  [`${server.idleRssMiB} MiB`, 'Idle memory'],
  [`${Math.round(server.coldStartMs.median)} ms`, 'Median cold start'],
  [`${server.revokeToRefusalMs} ms`, 'Access revocation to stream cutoff'],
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
              <p>Strimi is a self-hosted streaming app for you and the people you invite. One Rust binary serves the web app and API, with playback in any browser and guided <span class="whole">sign-in</span> for TV apps. Free and open source.</p>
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
              <p>English audio plays without subtitles. Other languages start with English subtitles enabled.</p>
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
              <p>Friends sign in with a passkey using their face, fingerprint, or screen lock. There is no shared password to manage.</p>
              <p>Revoke access to end their sessions and stop playback on every device.</p>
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
              <p>Search for a movie or show and add it to your library. Start watching each episode as soon as it is ready.</p>
              <p>With built-in downloads enabled, Strimi prepares the next season after you watch most of the current one.</p>
              <p>Friends can queue up to five unwatched requests at a time by default.</p>
            </div>
            <Request />
          </div>
          <div class="split turned" id="disk">
            <div class="lead stacked">
              <h2>Automatic disk cleanup.</h2>
              <p>When your disk passes 80%, Strimi removes finished shows and movies until usage drops back to 70%.</p>
              <p>Favorites, pinned titles, and active playback are protected. Cleanup stays in preview mode until you enable deletion.</p>
            </div>
            <Disk />
          </div>
          <ul class="facts three">
            {WAYS.map(([name, text]) => <li key={name}><h3>{name}</h3><p>{text}</p></li>)}
          </ul>
        </section>

        <section id="tv" class="bounds">
          <div class="lead">
            <h2>Connect any TV with a six-digit code.</h2>
            <div>
              <p>Strimi identifies your TV platform, recommends a free app, and provides the server address. Enter the TV's <span class="whole">six-digit</span> Quick Connect code to sign in.</p>
              <p>For apps that require a username and password, Strimi creates the <span class="whole">sign-in</span> credentials.</p>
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
              <p>One Docker image contains the Rust server and web app. The Compose setup adds Caddy for HTTPS and secure media delivery alongside your Jellyfin-compatible media server.</p>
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
            <a href="/install.md">Installation guide</a>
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
