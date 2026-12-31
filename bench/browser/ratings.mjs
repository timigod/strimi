/** Run with node --test bench/browser/ratings.mjs against the built server. */
import assert from 'node:assert/strict'
import path from 'node:path'
import { test } from 'node:test'
import { chromium, webkit } from 'playwright'
import { startMediaServer } from '../lib/media-server.mjs'
import { startOtherServices } from '../lib/other-services.mjs'
import { ROOT, startStrimi } from '../lib/strimi.mjs'

const sizes = { phone: { width: 390, height: 844 }, desktop: { width: 1280, height: 820 } }

for (const engine of [chromium, webkit]) {
  test(engine.name(), async (t) => {
    const browser = await engine.launch()
    t.after(() => browser.close())
    const media = await startMediaServer()
    t.after(() => media.close())
    const others = await startOtherServices()
    t.after(() => others.close())
    for (const [size, viewport] of Object.entries(sizes)) {
      for (const theme of ['dark', 'light']) {
        const label = [engine.name(), size, theme, 'ratings'].join('-')
        await t.test(label, async (t) => {
          const server = await startStrimi({ mediaOrigin: media.origin, more: others.env })
          t.after(() => server.stop())
          const context = await browser.newContext({
            viewport, hasTouch: size === 'phone', isMobile: size === 'phone', colorScheme: theme,
          })
          t.after(() => context.close())
          const [name, value] = (await server.signIn('Test Ratings', 'jf-ratings')).split('=')
          await context.addCookies([{ name, value, url: server.origin, httpOnly: true }])
          // Different titles keep each lookup cold even after the preceding recovery.
          for (const [view, route, title, score] of [
            ['film', '/title/movie/9021', 'The Glass Meadow', 77],
            ['show', '/title/tv/9101', 'Night Ferry', 87],
            ['search', '/browse', 'The Cartographer', 84],
            ['home', '', 'Harbor Lights', 87],
            ['browse', '/browse', 'Orbit of Small Things', 89],
          ]) {
            await t.test(view, async (t) => {
              const page = await context.newPage()
              t.after(() => page.close())
              const errors = []
              page.on('pageerror', (error) => errors.push(error.message))
              const shot = (view) => page.screenshot({ path: path.join(ROOT, 'bench/out/screenshots', label + '-' + view + '.png') })
              const button = (name) => page.getByRole('button', { name, exact: true })
              const card = (title) => page.locator('.title-card').filter({ hasText: title }).first()
              const search = page.getByLabel('Search films and shows')
              const notice = page.locator('.score-notice')
              const retry = notice.getByRole('button', { name: 'Try again' })

              others.ratings.available = false
              await page.goto(server.origin + '/app' + route)
              if (view === 'search') {
                const found = page.waitForResponse(r => r.url().includes('/api/catalog/search?'))
                await search.fill(title)
                await found
                await page.waitForFunction(() => document.querySelectorAll('.grid .title-card').length === 1)
              }
              const detail = route.startsWith('/title')
              const badge = detail ? page.locator('.scores .score') : card(title).locator('.score')
              const text = detail ? 'Scores are unavailable right now.' : 'Some scores are unavailable.'
              await notice.getByText(text, { exact: true }).waitFor()
              await retry.waitFor()
              assert.equal(await page.locator('html').getAttribute('data-theme'), theme)
              assert.equal(await badge.count(), 0)
              if (detail) {
                await page.getByRole('heading', { name: title, exact: true }).waitFor()
                await page.locator('.title-head .poster img').waitFor()
                assert.ok(await page.locator('.overview').isVisible())
                for (const action of view === 'film' ? ['Add to Strimi', 'Share', 'Seen it'] : ['Share', 'Watch S1 E1']) {
                  await button(action).click({ trial: true })
                }
                if (view === 'show') await page.locator('.episode').first().click({ trial: true })
              } else {
                await card(title).click({ trial: true })
                if (view === 'browse') assert.equal(await page.getByLabel('70+ only').isChecked(), false)
              }
              await retry.evaluate((el) => {
                const scroller = el.closest('.app-scroll')
                scroller.scrollTop += el.getBoundingClientRect().bottom - innerHeight + 120
              })
              assert.ok(await notice.evaluate((el) => {
                const [note, button] = Array.from(el.children, child => child.getBoundingClientRect())
                return note.left >= 0 && note.right <= button.left && button.right <= innerWidth &&
                  button.height >= 44 && el.scrollWidth <= el.clientWidth && document.documentElement.scrollWidth <= innerWidth
              }))
              await shot(view + '-outage')
              const url = page.url()
              const document = await page.evaluateHandle(() => window.document)
              const calls = others.requests.length
              others.ratings.available = true
              await retry.click()
              await badge.waitFor()
              await notice.waitFor({ state: 'detached' })
              assert.equal(await badge.textContent(), String(score))
              assert.ok(others.requests.slice(calls).some(r => r.path === '/bridge/internal/ratings/batch'))
              assert.equal(page.url(), url)
              assert.ok(await document.evaluate(previous => previous === window.document))
              await document.dispose()
              if (view === 'search') assert.equal(await search.inputValue(), title)
              if (!detail) await badge.scrollIntoViewIfNeeded()
              await shot(view + '-recovered')
              assert.deepEqual(errors, [])
            })
          }
        })
      }
    }
  })
}
