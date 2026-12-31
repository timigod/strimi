/** Run with node --test bench/browser/ratings-contract.mjs after the release build. */
import assert from 'node:assert/strict'
import path from 'node:path'
import { test } from 'node:test'
import { chromium, webkit } from 'playwright'
import { startMediaServer } from '../lib/media-server.mjs'
import { startOtherServices } from '../lib/other-services.mjs'
import { ROOT, startStrimi } from '../lib/strimi.mjs'

const phone = { width: 390, height: 844 }
const desktop = { width: 1280, height: 820 }
const library = (count) => Array.from({ length: count }, (_, i) => ({
  Id: String(i + 1).padStart(32, '0'), Type: 'Movie', Name: i ? `Film number ${i}` : 'Parasite',
  ProductionYear: 2019, ImageTags: {}, ProviderIds: { Tmdb: String(10000 + i) },
  DateCreated: '2025-03-01T12:00:00Z',
}))

for (const engine of [chromium, webkit]) {
  test(engine.name(), async (t) => {
    const browser = await engine.launch()
    t.after(() => browser.close())
    async function visit(t, route, { count, discover, ratingBatch }) {
      const media = await startMediaServer({ items: count ? library(count) : undefined })
      t.after(() => media.close())
      const others = await startOtherServices({ discover, ratingBatch })
      t.after(() => others.close())
      const { STRIMI_RATINGS_BRIDGE_URL, STRIMI_BRIDGE_SECRET } = others.env
      const more = count ? { STRIMI_RATINGS_BRIDGE_URL, STRIMI_BRIDGE_SECRET } : others.env
      const server = await startStrimi({ mediaOrigin: media.origin, more })
      t.after(() => server.stop())
      const page = await browser.newPage({ viewport: phone, isMobile: true, hasTouch: true })
      t.after(() => page.close())
      const [name, value] = (await server.signIn('Test Scores', 'jf-scores')).split('=')
      await page.context().addCookies([{ name, value, url: server.origin, httpOnly: true }])
      const errors = []
      page.on('pageerror', e => errors.push(e.message))
      t.after(() => assert.deepEqual(errors, []))
      await page.goto(server.origin + '/app' + route)
      const document = await page.evaluateHandle(() => window.document)
      const url = page.url()
      const checkRetry = async () => {
        await page.getByRole('button', { name: 'Try again', exact: true }).click()
        await page.getByRole('button', { name: 'Try again', exact: true }).waitFor({ state: 'detached' })
        assert.equal(page.url(), url)
        assert.ok(await document.evaluate(old => old === window.document))
      }
      const shot = label => page.screenshot({ path: path.join(ROOT, 'bench/out/screenshots', `${engine.name()}-scores-${label}.png`) })
      return { page, shot, checkRetry, notice: page.locator('.score-notice'), cards: page.locator('.grid .title-card') }
    }

    function respond(items, json, value = 88, flags = {}) {
      const rows = items.map(item => [`${item.mediaType}:${item.id}`, { metacritic: value, rottenTomatoes: value }])
      return json({ ...flags, ratings: Object.fromEntries(rows) })
    }

    for (const count of [201, 400, 610]) {
      await t.test(`${count} titles load all batches on first visit`, async t => {
        const batches = []
        const { page, shot, notice, cards } = await visit(t, '/library', {
          count, ratingBatch(items, json) {
            batches.push(items.length)
            return respond(items, json)
          },
        })
        await cards.nth(count - 1).waitFor({ state: 'attached' })
        assert.equal(await notice.count(), 0)
        assert.equal(await cards.locator('.score').count(), count)
        assert.deepEqual(batches, { 201: [200, 1], 400: [200, 200], 610: [200, 200, 200, 10] }[count])
        if (count !== 201) return
        for (const viewport of [phone, desktop]) {
          await page.setViewportSize(viewport)
          await page.evaluate(() => document.fonts.ready)
          assert.ok(await cards.evaluateAll(nodes => nodes.every(card => {
            const words = card.querySelector('.art-words').getBoundingClientRect()
            const badge = card.querySelector('.score').getBoundingClientRect()
            return words.height > 0 && words.bottom < badge.top
          })))
          await shot('posterless-' + viewport.width)
        }
        await page.setViewportSize(phone)
        const search = page.getByLabel('Find in the library')
        await search.fill('parasite 2019')
        assert.equal(await cards.count(), 1)
        assert.equal(await cards.locator('.name').innerText(), 'Parasite')
        assert.equal(await cards.locator('.meta').innerText(), '2019')
        await shot('year')
        await search.fill('parasite 2020')
        assert.equal(await cards.count(), 0)
      })
    }

    await t.test('a later failed batch retries only missing titles', async t => {
      const batches = []
      const { cards, notice, checkRetry, shot } = await visit(t, '/library', {
        count: 400, ratingBatch(items, json) {
          batches.push(items.length)
          if (batches.length === 2) return json({}, 503)
          return respond(items, json, batches.length === 1 ? 88 : 92)
        },
      })
      await notice.waitFor()
      assert.equal(await cards.locator('.score').count(), 200)
      await shot('second-batch')
      await checkRetry()
      assert.deepEqual(batches, [200, 200, 200])
      assert.equal(await cards.locator('.score').count(), 400)
      assert.equal(await cards.first().locator('.score').innerText(), '88')
      assert.equal(await cards.last().locator('.score').innerText(), '92')
      await shot('second-batch-recovered')
    })

    for (const [view, route] of [['title', '/title/movie/9021'], ['library', '/library'], ['browse', '/browse']]) {
      for (const flag of [{ degraded: true }, { complete: false }, { inFlight: true }, null]) {
        const state = flag ? Object.keys(flag)[0] : 'unrated'
        await t.test(view + ' ' + state, async t => {
          let healthy = false
          const { page, notice, checkRetry, shot } = await visit(t, route, {
            count: view === 'library' ? 12 : undefined,
            ratingBatch: (items, json) => healthy ? respond(items, json, 92) : respond(items, json, flag ? 88 : null, flag ?? {}),
          })
          await page.locator(view === 'title' ? '.title-head' : '.grid .title-card').first().waitFor()
          const score = page.locator(view === 'title' ? '.scores .score' : '.grid .score').first()
          if (!flag) {
            assert.equal(await notice.count(), 0)
            assert.equal(await score.count(), 0)
            await shot(view + '-unrated')
            return
          }
          await notice.getByText(view === 'title' ? 'Scores are unavailable right now.' : 'Some scores are unavailable.', { exact: true }).waitFor()
          if (view === 'title') await notice.evaluate(el => el.scrollIntoView({ block: 'center' }))
          assert.equal(await score.innerText(), '88')
          await shot(view + '-' + state)
          healthy = true
          await checkRetry()
          assert.equal(await score.innerText(), '92')
          await shot(view + '-' + state + '-recovered')
        })
      }
    }

    await t.test('catalog pagination retries page two once with the score filter on', async t => {
      const pages = []
      const { page, cards, notice, checkRetry, shot } = await visit(t, '/browse?type=movie&good=1', {
        ratingBatch: (items, json) => respond(items, json),
        discover(result, number, json) {
          pages.push(number)
          if (pages.length === 2) return json({}, 503)
          return json({ ...result, page: number, totalPages: 2, results: result.results.slice(3 * (number - 1), 3 * number) })
        },
      })
      await page.getByText('Could not load more titles from the catalog.').waitFor()
      assert.ok(await page.getByLabel('70+ only').isChecked())
      assert.equal(await notice.count(), 0)
      const names = cards.locator('.name')
      const before = await names.allTextContents()
      assert.equal(before.length, 3)
      assert.equal(await cards.locator('.score').count(), 3)
      await shot('catalog')
      await checkRetry()
      const after = await names.allTextContents()
      assert.deepEqual(after.slice(0, 3), before)
      assert.equal(after.length, 6)
      assert.equal(new Set(after).size, 6)
      assert.deepEqual(pages, [1, 2, 2])
      assert.equal(await notice.count(), 0)
      await shot('catalog-recovered')
    })
  })
}
