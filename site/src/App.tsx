import { useEffect, useState } from 'preact/hooks'
import { MEASURED, REPO } from './config.ts'
import { Install } from './Install.tsx'
import { Friends } from './scenes/Friends.tsx'
import { Hero } from './scenes/Hero.tsx'
import { Icon, Mark } from './scenes/parts.tsx'
import { Request } from './scenes/Request.tsx'
import { Tv } from './scenes/Tv.tsx'

type Theme = 'dark' | 'light'
declare global {
  interface Window { strimiTheme?: { use: (theme: Theme, keep: boolean) => void } }
}

/** One button. The style sheet draws the theme it goes to, so it is right before any script has run. */
function ThemeSwitch() {
  const [theme, setTheme] = useState<Theme>()
  useEffect(() => setTheme(document.documentElement.dataset.theme === 'light' ? 'light' : 'dark'), [])
  const flip = (): void => {
    const next = theme === 'light' ? 'dark' : 'light'
    window.strimiTheme?.use(next, true)
    setTheme(next)
  }
  return <button class="flip" type="button" aria-label={theme === 'light' ? 'Use the dark theme' : 'Use the light theme'} onClick={flip}><Icon name="sun" /><Icon name="moon" /></button>
}

const SCORECARD = `${REPO}/blob/main/bench/baselines/scorecard.json`

/** The whole program in four numbers, each from the benchmark run. */
const NUMBERS: [string, string, string][] = [
  [MEASURED.binaryMiB, 'MiB', 'The whole program'],
  [MEASURED.idleMiB, 'MiB', 'Memory when idle'],
  [MEASURED.startMs, 'ms', 'To start'],
  [MEASURED.shellKiB, 'KiB', 'First visit download'],
]

export function App() {
  return (
    <>
      <header class="bounds bar">
        <a href="/" class="wordmark"><Mark />Strimi</a>
        <nav aria-label="Strimi">
          <a class="roomy" href="/install">Install guide</a>
          <a href={REPO}>GitHub</a>
        </nav>
        <ThemeSwitch />
      </header>
      <main>
        <section class="opening">
          <div class="bounds">
            <h1>Your own <span class="whole">streaming service.</span></h1>
            <p>Strimi runs in front of your Jellyfin server. <span class="whole">Free and open source.</span></p>
            <a class="button primary" href="#install">Install</a>
          </div>
          <Hero />
        </section>

        <section id="friends" class="bounds">
          <Friends><h2>Friends get in <span class="whole">with a link.</span></h2></Friends>
        </section>

        <section id="requests" class="bounds pair turned">
          <div class="words">
            <h2><span class="line">They ask for a title.</span> <span class="line">It shows up.</span></h2>
            <p>The first episode plays while the rest of the season is still arriving.</p>
          </div>
          <Request />
        </section>

        <section id="tv" class="bounds pair">
          <div class="words">
            <h2>On the TV with <span class="whole">a six-digit code.</span></h2>
            <p>Strimi plays through a free app on Apple TV, LG, Samsung, Google TV, Fire TV, Roku and Xbox.</p>
          </div>
          <Tv />
        </section>

        <section id="small" class="bounds">
          <h2>One small program.</h2>
          <ul class="numbers">
            {NUMBERS.map(([value, unit, name]) => <li key={name}><b>{value}<span> {unit}</span></b>{name}</li>)}
          </ul>
          <p class="measured"><a href={SCORECARD}>How the numbers were measured</a></p>
          <dl class="specs">
            <div><dt>Media server</dt><dd>Jellyfin, or any server that speaks its API.</dd></div>
            <div><dt>Privacy</dt><dd>The browser never gets your media server's address or its key.</dd></div>
            <div><dt>Requests</dt><dd>Optional. Through Seerr, Radarr and Sonarr, or built in with the sources you connect.</dd></div>
            <div><dt>Disk cleanup</dt><dd>Optional. It <a href="/install#disk-cleanup">only previews</a> until you switch deletion on.</dd></div>
          </dl>
        </section>

        <section id="install" class="bounds pair">
          <div class="words">
            <h2>Install it.</h2>
            <p>You need Docker Compose, a domain, and a Jellyfin server.</p>
            <p><a href="/install">Read the full guide</a></p>
          </div>
          <Install />
        </section>
      </main>
      <footer class="bounds">
        <a href="/" class="wordmark"><Mark />Strimi</a>
        <nav aria-label="More about Strimi">
          <a href="/install">Install guide</a>
          <a href={REPO}>GitHub</a>
          <a href={SCORECARD}>Benchmarks</a>
          <a href={`${REPO}/blob/main/SECURITY.md`}>Security</a>
          <a href="/licenses.txt">Licenses</a>
        </nav>
        <p>The films and shows pictured are made up.</p>
      </footer>
    </>
  )
}
