#!/usr/bin/env node
/**
 * Drives the real app, served by the real program, in Chromium and WebKit at
 * three sizes. Shorter runs look at one thing each, some with a slow media server.
 *
 *   node bench/browser/run.mjs [--only chromium-phone]
 */
import { createHash } from 'node:crypto'
import fs from 'node:fs/promises'
import path from 'node:path'
import { chromium, webkit } from 'playwright'
import { startMediaServer } from '../lib/media-server.mjs'
import { startOtherServices } from '../lib/other-services.mjs'
import { main, round } from '../lib/report.mjs'
import { client, startStrimi } from '../lib/strimi.mjs'
import { anotherApp, darkAndLight, edges, endOfFilm, fullScreen, longSilence, lostPicture, mouseDrags, quickChoices, slowStart, subtitlesOnAPhone, timeline } from './one-thing.mjs'
import { atHome, catalogUpdates, coldEntry, connecting, onItsOwn, roomForOneMore, runningIt, whatWasWatched, wholeTitle } from './front-door.mjs'
import { manyTracks, sessionRanOut, signUnderTheTitle, waysOut, wordsBesideThePanel } from './real-files.mjs'
import { recovery, revocation } from './slow-network.mjs'
import { walk } from './walk.mjs'
import { upNext, handsFree, missingEpisode, autoplaySetting, terminalCredits } from './up-next.mjs'
import { viewerEntry, viewerRequests, viewerSharing, viewerPlayback } from './viewer-reality.mjs'
import { nativeAcquisition } from './acquisition.mjs'
import { nativePlayback } from './native.mjs'

const episodes = [upNext, handsFree, missingEpisode, autoplaySetting, terminalCredits]
const ENGINES = { chromium, webkit }
/**
 * Chromium plays nothing on a page that nobody has touched. Looking at a page
 * from here counts as a touch, so a film opened by its address would play or
 * stay paused by which came first.
 */
const LAUNCH = { chromium: { args: ['--autoplay-policy=no-user-gesture-required'] }, webkit: {} }
const VIEWPORTS = {
  phone: { width: 390, height: 844 },
  tablet: { width: 768, height: 1024 },
  desktop: { width: 1280, height: 820 },
}
export const SCREENSHOTS = path.resolve(import.meta.dirname, '../out/screenshots')
// WebKit media and the local fixture servers are more reliable when a small
// number of real playback pages share the host. Keep the run deterministic.
const AT_ONCE = 2
const RUN_LIMIT_MS = 90_000
const diagnostic = (text) => String(text).replace(/\/stream\/[^\s"']+/g, '/stream/...')
const FROZEN = 'The page does not answer'
const only = process.argv.includes('--only') ? process.argv[process.argv.indexOf('--only') + 1] : undefined

await main('browser', 480_000, async ({ check, measured }) => {
  await fs.rm(SCREENSHOTS, { recursive: true, force: true })
  await fs.mkdir(SCREENSHOTS, { recursive: true })
  /** What has to be closed again, newest first, even when a later start fails. */
  const closing = []
  const started = async (starting, close) => {
    const one = await starting
    closing.unshift(() => close(one))
    return one
  }
  const browsers = {}
  measured.engines = {}
  measured.frozenPages = 0
  try {
    const media = await started(startMediaServer(), (one) => one.close())
    const slowMedia = await started(startMediaServer(), (one) => one.close())
    slowMedia.settings.segmentDelayMs = 1_850
    const others = await started(startOtherServices(), (one) => one.close())
    const strimi = await started(startStrimi({ mediaOrigin: media.origin, more: others.env }), (one) => one.stop())
    // Whoever is first runs the place. Everybody after that is a friend.
    await strimi.signIn('Timi', 'jf-timi')
    const slowStrimi = await started(startStrimi({ mediaOrigin: slowMedia.origin }), (one) => one.stop())
    for (const [name, type] of Object.entries(ENGINES)) {
      browsers[name] = await started(type.launch({ timeout: 20_000, ...LAUNCH[name] }), (one) => one.close())
      measured.engines[name] = browsers[name].version()
    }
    /**
     * WebKit for Linux sometimes locks up inside its own media library, with the
     * page's process asleep and no script able to run. Safari does not use that
     * library. Such a run is made once more, and counted in the scorecard. A
     * check that failed is reported whatever happens next, and never repeated.
     */
    const inPage = async (...run) => {
      if (await tryInPage(1, ...run) !== FROZEN) return
      measured.frozenPages += 1
      await tryInPage(2, ...run)
    }
    /** Opens a signed-in page and hands it to one run, which reports under its own name. */
    const tryInPage = async (attempt, server, mediaServer, engine, size, run) => {
      const name = `${engine}-${size}`
      const label = run === walk ? name : `${name}-${run.name}`
      if (only === 'hardening' ? run !== coldEntry : only === 'acquisition' ? run !== nativeAcquisition : only === 'viewer' ? !run.name.startsWith('viewer') : only === 'episodes' ? !episodes.includes(run) : only && !label.startsWith(only)) return
      const viewport = VIEWPORTS[size]
      const context = await browsers[engine].newContext({
        viewport, hasTouch: size !== 'desktop', isMobile: size !== 'desktop', colorScheme: 'dark',
        ...(engine === 'chromium' && { permissions: ['clipboard-read', 'clipboard-write'] }),
      })
      context.setDefaultTimeout(12_000)
      const person = `${label.replaceAll('-', ' ')}${attempt > 1 ? ' again' : ''}`
      const viewer = `jf-${person.replaceAll(' ', '-')}`
      const cookie = await server.signIn(person, viewer)
      const [cookieName, value] = cookie.split('=')
      await context.addCookies([{ name: cookieName, value, url: server.origin, httpOnly: true, sameSite: 'Lax' }])
      const page = await context.newPage()
      const problems = []
      const outside = []
      page.on('pageerror', (error) => check(`${label}: uncaught page error`, false, diagnostic(error)))
      page.on('console', (message) => {
        if (message.type() !== 'error') return
        problems.push(diagnostic(message.text()))
        // Browser network diagnostics also use the error level. Only script
        // calls have arguments. Fail these even on walks that test refused requests.
        if (message.args().length) check(`${label}: console.error`, false, diagnostic(message.text()))
      })
      // WebKit screenshots insert exactly this empty rule to synchronise animations.
      // Permit only that rule on test documents, keeping every console error visible.
      if (engine === 'webkit' && [walk, nativeAcquisition, viewerRequests, viewerSharing, viewerPlayback, onItsOwn, ...episodes].includes(run)) {
        await page.route(/\/app(?:\/|$)/, async (route) => {
          if (route.request().resourceType() !== 'document') return route.continue()
          const response = await route.fetch()
          const headers = response.headers()
          const hash = createHash('sha256').update('body {}').digest('base64')
          headers['content-security-policy'] = headers['content-security-policy'].replace("style-src 'self'", `style-src 'self' 'sha256-${hash}'`)
          await route.fulfill({ response, headers })
        })
      }
      page.on('request', (request) => {
        if (!request.url().startsWith(server.origin) && !/^(blob|data|about):/.test(request.url())) outside.push(request.url())
      })
      const passes = []
      const mine = (title, passed, detail) => {
        if (passed) passes.push(title)
        else check(`${label}: ${title}`, false, detail)
      }
      const began = performance.now()
      let late
      const tooLate = new Promise((_, fail) => {
        late = setTimeout(() => fail(new Error('This run did not end by itself')), RUN_LIMIT_MS)
      })
      try {
        await Promise.race([tooLate, run({
          page, context, engine, size, viewport, name, origin: server.origin, media: mediaServer, problems, outside,
          check: mine, measured, person, viewer, server, api: client(server.origin, cookie), signIn: () => server.signIn(person), round,
          shot: async (view, on = page) => {
            // Long enough for a fade to finish.
            await on.waitForTimeout(260)
            await on.screenshot({ path: path.join(SCREENSHOTS, `${name}-${view}.png`) })
          },
        })])
      } catch (error) {
        await page.screenshot({ path: path.join(SCREENSHOTS, `${label}-FAILED.png`), timeout: 5_000 }).catch(() => undefined)
        const stuck = new Promise((done) => setTimeout(done, 5_000, FROZEN))
        const video = await Promise.race([stuck, page.evaluate(() => {
          const { currentTime, readyState, networkState, paused, seeking, ended, error, buffered } = document.querySelector('video')
          const ranges = Array.from({ length: buffered.length }, (_, index) => [buffered.start(index), buffered.end(index)])
          return { currentTime, readyState, networkState, paused, seeking, ended, error: error?.message, ranges, path: location.pathname }
        }).catch(String)])
        if (video === FROZEN && engine === 'webkit' && attempt === 1) {
          passes.length = 0
          console.log(`${label}: the page froze, so this is run once more`)
          return FROZEN
        }
        mine('ran to its end', false, { error: String(error).slice(0, 400), at: /[\w-]+\.mjs:\d+(?=:\d+\)?$)/m.exec(String(error.stack).replace(/^.*run\.mjs.*$/gm, ''))?.[0], video })
      } finally {
        clearTimeout(late)
        for (const title of passes) check(`${label}: ${title}`, true)
        // A page that is stuck can keep its context from closing. Closing the browser ends it.
        await Promise.race([context.close(), new Promise((done) => setTimeout(done, 5_000))])
        console.log(`${label}: ${round((performance.now() - began) / 1000)} s`)
      }
    }
    const runs = Object.keys(ENGINES).flatMap((engine) => [
      [strimi, media, engine, 'phone', nativeAcquisition],
      [strimi, media, engine, 'desktop', viewerEntry],
      [strimi, media, engine, 'phone', viewerRequests],
      [strimi, media, engine, 'phone', viewerSharing],
      [strimi, media, engine, 'desktop', viewerPlayback],
      [strimi, media, engine, 'desktop', upNext],
      [strimi, media, engine, 'desktop', handsFree],
      [strimi, media, engine, 'desktop', terminalCredits],
      [strimi, media, engine, 'phone', missingEpisode],
      [strimi, media, engine, 'phone', autoplaySetting],
      ...Object.keys(VIEWPORTS).map((size) => [strimi, media, engine, size, walk]),
      [slowStrimi, slowMedia, engine, 'desktop', recovery],
      [slowStrimi, slowMedia, engine, 'phone', revocation],
      [strimi, media, engine, 'phone', atHome],
      [strimi, media, engine, 'desktop', atHome],
      [strimi, media, engine, 'phone', wholeTitle],
      [strimi, media, engine, 'phone', catalogUpdates],
      [strimi, media, engine, 'desktop', connecting],
      [strimi, media, engine, 'phone', connecting],
      [strimi, media, engine, 'phone', whatWasWatched],
      [strimi, media, engine, 'phone', roomForOneMore],
      [strimi, media, engine, 'desktop', roomForOneMore],
      [strimi, media, engine, 'desktop', coldEntry],
      [strimi, media, engine, 'phone', coldEntry],
      [strimi, media, engine, 'desktop', runningIt],
      [strimi, media, engine, 'phone', runningIt],
      [slowStrimi, slowMedia, engine, 'phone', onItsOwn],
      [strimi, media, engine, 'phone', timeline],
      [strimi, media, engine, 'desktop', mouseDrags],
      [strimi, media, engine, 'phone', subtitlesOnAPhone],
      [strimi, media, engine, 'phone', quickChoices],
      [strimi, media, engine, 'desktop', endOfFilm],
      [strimi, media, engine, 'desktop', fullScreen],
      [strimi, media, engine, 'phone', lostPicture],
      [strimi, media, engine, 'phone', edges],
      [strimi, media, engine, 'desktop', longSilence],
      [strimi, media, engine, 'phone', darkAndLight],
      [strimi, media, engine, 'desktop', anotherApp],
      [strimi, media, engine, 'phone', manyTracks],
      [strimi, media, engine, 'desktop', manyTracks],
      [strimi, media, engine, 'desktop', waysOut],
      [strimi, media, engine, 'phone', signUnderTheTitle],
      [strimi, media, engine, 'desktop', wordsBesideThePanel],
      [strimi, media, engine, 'phone', sessionRanOut],
      [strimi, media, engine, 'desktop', sessionRanOut],
    ])
    // Only hls.js has a patience of its own to set. First, because it only waits.
    runs.unshift([strimi, media, 'chromium', 'desktop', slowStart])
    runs.unshift([strimi, media, 'webkit', 'phone', nativePlayback])
    await Promise.all(Array.from({ length: AT_ONCE }, async () => {
      while (runs.length > 0) await inPage(...runs.shift())
    }))
    if (!only) {
      check('the media server never saw a cookie', [...media.requests, ...slowMedia.requests].every((request) => !request.headerNames.includes('cookie')))
      check('no server error was logged', strimi.errors.length + slowStrimi.errors.length === 0, [...strimi.errors, ...slowStrimi.errors])
    }
  } finally {
    for (const close of closing) await close().catch((error) => console.error(`Closing: ${error}`))
  }
})
