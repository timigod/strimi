#!/usr/bin/env node
/**
 * Drives the real app, served by the real program, in Chromium and WebKit at
 * three sizes. Two more runs per engine use a slow media server.
 *
 *   node bench/browser/run.mjs [--only chromium-phone]
 */
import fs from 'node:fs/promises'
import path from 'node:path'
import { chromium, webkit } from 'playwright'
import { startMediaServer } from '../lib/media-server.mjs'
import { main, round } from '../lib/report.mjs'
import { client, startStrimi } from '../lib/strimi.mjs'
import { recovery, revocation } from './slow-network.mjs'
import { walk } from './walk.mjs'

const ENGINES = { chromium, webkit }
const VIEWPORTS = {
  phone: { width: 390, height: 844 },
  tablet: { width: 768, height: 1024 },
  desktop: { width: 1280, height: 820 },
}
export const SCREENSHOTS = path.resolve(import.meta.dirname, '../out/screenshots')
const only = process.argv.includes('--only') ? process.argv[process.argv.indexOf('--only') + 1] : undefined

await main('browser', 110_000, async ({ check, measured }) => {
  await fs.rm(SCREENSHOTS, { recursive: true, force: true })
  await fs.mkdir(SCREENSHOTS, { recursive: true })
  const media = await startMediaServer()
  const slowMedia = await startMediaServer()
  slowMedia.settings.segmentDelayMs = 1_850
  const strimi = await startStrimi({ mediaOrigin: media.origin })
  const slowStrimi = await startStrimi({ mediaOrigin: slowMedia.origin })
  const browsers = {}
  measured.engines = {}
  try {
    for (const [name, type] of Object.entries(ENGINES)) {
      browsers[name] = await type.launch({ timeout: 20_000 })
      measured.engines[name] = browsers[name].version()
    }
    /** Opens a signed-in page and hands it to one run, which reports under its own name. */
    const inPage = async (server, mediaServer, engine, size, run) => {
      const name = `${engine}-${size}`
      const label = run === walk ? name : `${name}-${run.name}`
      if (only && !label.startsWith(only)) return
      const viewport = VIEWPORTS[size]
      const context = await browsers[engine].newContext({
        viewport, hasTouch: size !== 'desktop', isMobile: size !== 'desktop',
        ...(engine === 'chromium' && { permissions: ['clipboard-read', 'clipboard-write'] }),
      })
      context.setDefaultTimeout(12_000)
      const person = label.replaceAll('-', ' ')
      const cookie = await server.signIn(person)
      const [cookieName, value] = cookie.split('=')
      await context.addCookies([{ name: cookieName, value, url: server.origin, httpOnly: true, sameSite: 'Lax' }])
      const page = await context.newPage()
      const problems = []
      const outside = []
      page.on('pageerror', (error) => problems.push(String(error)))
      page.on('console', (message) => message.type() === 'error' && problems.push(message.text()))
      page.on('request', (request) => {
        if (!request.url().startsWith(server.origin) && !/^(blob|data|about):/.test(request.url())) outside.push(request.url())
      })
      const mine = (title, passed, detail) => check(`${label}: ${title}`, passed, detail)
      try {
        await run({
          page, context, engine, size, viewport, name, origin: server.origin, media: mediaServer, problems, outside,
          check: mine, measured, person, api: client(server.origin, cookie), signIn: () => server.signIn(person), round,
          shot: async (view) => {
            // Long enough for a fade to finish.
            await page.waitForTimeout(260)
            await page.screenshot({ path: path.join(SCREENSHOTS, `${name}-${view}.png`) })
          },
        })
      } catch (error) {
        await page.screenshot({ path: path.join(SCREENSHOTS, `${label}-FAILED.png`) }).catch(() => undefined)
        const video = await page.evaluate(() => {
          const { currentTime, readyState, networkState, paused, seeking, ended, error, buffered } = document.querySelector('video')
          const ranges = Array.from({ length: buffered.length }, (_, index) => [buffered.start(index), buffered.end(index)])
          return { currentTime, readyState, networkState, paused, seeking, ended, error: error?.message, ranges, path: location.pathname }
        }).catch(String)
        mine('ran to its end', false, { error: String(error).slice(0, 400), video })
      } finally {
        await context.close()
      }
    }
    await Promise.all(Object.keys(ENGINES).flatMap((engine) => [
      ...Object.keys(VIEWPORTS).map((size) => inPage(strimi, media, engine, size, walk)),
      inPage(slowStrimi, slowMedia, engine, 'desktop', recovery),
      inPage(slowStrimi, slowMedia, engine, 'phone', revocation),
    ]))
    if (!only) {
      check('the media server never saw a cookie', [...media.requests, ...slowMedia.requests].every((request) => !request.cookie))
      check('no server error was logged', strimi.errors.length + slowStrimi.errors.length === 0, [...strimi.errors, ...slowStrimi.errors])
    }
  } finally {
    await Promise.all(Object.values(browsers).map((browser) => browser.close()))
    await Promise.all([strimi.stop(), slowStrimi.stop()])
    await Promise.all([media.close(), slowMedia.close()])
  }
})
