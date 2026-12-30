import scorecard from '../../bench/baselines/scorecard.json'
import { useEffect, useState } from 'preact/hooks'
import { REPO } from './config.ts'
import { Install } from './Install.tsx'
import { Disk } from './scenes/Disk.tsx'
import { Hero } from './scenes/Hero.tsx'
import { Icon, Wordmark } from './scenes/parts.tsx'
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
  // The page is drawn before anybody's choice is known. `theme.js` has set the colours by then.
  const [theme, setTheme] = useState<Theme>()
  useEffect(() => setTheme(document.documentElement.dataset.theme === 'light' ? 'light' : 'dark'), [])
  const choose = (next: Theme): void => {
    window.strimiTheme?.use(next, true)
    setTheme(next)
  }
  return (
    <div class="themes" role="group" aria-label="Page theme">
      <button type="button" aria-pressed={theme === 'dark'} onClick={() => choose('dark')}><Icon name="moon" />Dark</button>
      <button type="button" aria-pressed={theme === 'light'} onClick={() => choose('light')}><Icon name="sun" />Light</button>
    </div>
  )
}

const PLACES = [['#watch', 'Watch'], ['#share', 'Share'], ['#request', 'Request'], ['#tv', 'TV'], ['#install', 'Install']] as const

const WATCHING: [IconName, string, string][] = [
  ['again', 'One place everywhere', 'Pause on the TV and carry on in the browser, from the same second.'],
  ['film', 'Up Next waits', 'The next episode is offered at the end. If there is a scene after the credits, it waits for that too.'],
  ['diary', 'A diary that travels', 'Every film you finish is written down. It moves to and from Letterboxd as a CSV file.'],
  ['lock', 'Your server stays hidden', 'Browsers get signed addresses that expire. They never see your media server or its key.'],
]

const WAYS: [string, string][] = [
  ['Let Strimi do it', 'Requests, downloads, subtitles and cleanup are built in. They do the work of six separate services. You add your own sources. Strimi comes with none.'],
  ['Keep what you have', 'Point Strimi at the request and download services you already run. It shows how far each title is.'],
  ['Only play', 'Leave it all off. Strimi still plays your library, and a request becomes a wish that comes true when the title appears.'],
]

const TVS: [IconName, string][] = [
  ['box', 'Apple TV'], ['connect', 'LG TV'], ['connect', 'Samsung TV'], ['stick', 'Chromecast or Google TV'], ['stick', 'Fire TV'],
  ['box', 'Roku'], ['console', 'Xbox'], ['phone', 'iPhone or iPad'], ['phone', 'Android phone'], ['laptop', 'Computer'],
]

/** Measured, never estimated. The project's own benchmark writes the file these come from. */
const { measuredOn, server, shellGzipBytes } = scorecard
const NUMBERS: [string, string][] = [
  [`${(shellGzipBytes.total / 1024).toFixed(1)} KiB`, 'The first visit, gzipped. The player loads when it is needed.'],
  [`${server.binaryMiB} MiB`, 'The whole program, with the web app inside'],
  [`${server.idleRssMiB} MiB`, 'Memory while it waits'],
  [`${Math.round(server.coldStartMs.median)} ms`, 'To start, at the median'],
  [`${server.revokeToRefusalMs} ms`, 'From taking access back to the first refused request'],
]
const MEASURED = new Date(measuredOn.date).toLocaleDateString('en-GB', { day: 'numeric', month: 'long', year: 'numeric', timeZone: 'UTC' })

export function App() {
  return (
    <>
      <header class="bounds bar">
        <a href="/" class="wordmark" aria-label="Strimi"><Wordmark /></a>
        <nav aria-label="On this page">{PLACES.map(([to, name]) => <a key={to} href={to}>{name}</a>)}</nav>
        <Themes />
        <a class="source" href={REPO}>GitHub</a>
      </header>
      <main>
        <section class="opening">
          <div class="bounds intro">
            <h1>Movie night, from your own server.</h1>
            <div>
              <p>Watch your own films and shows with friends, in any browser or on the TV. One small program. Free and open source.</p>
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
            <h2>It knows when you need subtitles.</h2>
            <div>
              <p>English sound plays without them. Any other language starts with English subtitles on.</p>
              <p>Styled ones keep their place, font and color.</p>
            </div>
          </div>
          <Watch />
          <ul class="bounds facts four">
            {WATCHING.map(([icon, name, text]) => <li key={name}><Icon name={icon} /><h3>{name}</h3><p>{text}</p></li>)}
          </ul>
        </section>

        <section id="share" class="bounds">
          <div class="lead">
            <h2>An invite works once. A&nbsp;passkey does the rest.</h2>
            <div>
              <p>Send a friend a link. They join with their face, finger or screen lock. There is no password to share or to lose.</p>
              <p>Take access back, and their streams stop on every device.</p>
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
              <h2>Ask for a show. Start with episode one.</h2>
              <p>Search for a title and add it. You can watch each episode as soon as it arrives.</p>
              <p>When most of a season is watched, Strimi gets the next one ready.</p>
              <p>A friend can have five titles waiting that they have not started.</p>
            </div>
            <Request />
          </div>
          <div class="split turned" id="disk">
            <div class="lead stacked">
              <h2>It makes room before the disk is full.</h2>
              <p>Above 80 percent, Strimi removes what people are done with. It stops at 70.</p>
              <p>Favorites, pins and anything playing are safe. Nothing is removed until you turn cleanup on.</p>
            </div>
            <Disk />
          </div>
          <ul class="facts three">
            {WAYS.map(([name, text]) => <li key={name}><h3>{name}</h3><p>{text}</p></li>)}
          </ul>
        </section>

        <section id="tv" class="bounds">
          <div class="lead">
            <h2>Two questions, six digits, and it is on the TV.</h2>
            <div>
              <p>Strimi asks what you see on your TV and names the free app to install. Then you type the code on the screen.</p>
              <p>Infuse and other apps that want a password get a sign-in of their own.</p>
            </div>
          </div>
          <Tv />
          <ul class="sets" aria-label="Step by step guides for">
            {TVS.map(([icon, name]) => <li key={name}><Icon name={icon} />{name}</li>)}
          </ul>
        </section>

        <section id="install" class="bounds">
          <div class="lead">
            <h2>Run it on your own machine.</h2>
            <div>
              <p>One container holds the server, the web app and the streams. It plays from a media server that speaks the Jellyfin API.</p>
            </div>
          </div>
          <Install />
          <div class="receipt" id="measured">
            <h3>What it needs</h3>
            <dl>{NUMBERS.map(([number, text]) => <div key={text}><dt>{number}</dt><dd>{text}</dd></div>)}</dl>
            <p>Measured on {MEASURED} on a Linux server with {measuredOn.threads} threads. <a href={`${REPO}/blob/main/bench/baselines/scorecard.json`}>See every number</a></p>
          </div>
        </section>
      </main>
      <footer>
        <div class="bounds">
          <p class="wordmark"><Wordmark /></p>
          <nav aria-label="Strimi elsewhere">
            <a href="/install.md">Installation steps</a>
            <a href={REPO}>Source code</a>
            <a href={`${REPO}/issues`}>Report a problem</a>
            <a href="/licenses.txt">Licenses</a>
          </nav>
          <div class="legal">
            <p>MIT or Apache 2.0, at your choice.</p>
            <p>The films on this page are made up. This page loads nothing from any other site and does not track you.</p>
          </div>
        </div>
      </footer>
    </>
  )
}
