/**
 * Builds the page and looks at it the way people will: Chromium and WebKit, a desk and a phone, dark and
 * light. Every scene is worked by hand, and pictures of all of it go to out/screenshots.
 *
 * `npm run verify -- webkit` looks with one of them only.
 */
import { execFileSync } from 'node:child_process'
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync } from 'node:fs'
import { extname, join, resolve } from 'node:path'
import { chromium, webkit } from 'playwright'
import { PNG } from 'pngjs'
import { rules, serve } from './serve.mjs'

const root = resolve(import.meta.dirname, '..')
const dist = join(root, 'dist')
const shots = join(root, 'out/screenshots')
const ENGINES = Object.entries({ chromium, webkit }).filter(([name]) => !process.argv[2] || process.argv[2] === name)
if (!ENGINES.length) throw new Error(`There is no ${process.argv[2]} here, only chromium and webkit`)
const wrong = []
const check = (good, what) => void (good || wrong.push(what))
const read = (...path) => readFileSync(join(root, ...path), 'utf8')

// What is on disk.
execFileSync(process.execPath, [join(root, 'node_modules/typescript/bin/tsc'), '--noEmit'], { cwd: root, stdio: 'inherit' })
execFileSync(process.execPath, [join(root, 'scripts/build.mjs')], { cwd: root, stdio: 'inherit' })
rmSync(shots, { recursive: true, force: true })
mkdirSync(shots, { recursive: true })

const og = PNG.sync.read(readFileSync(join(dist, 'og.png')))
check(og.width === 1200 && og.height === 630, `og.png is ${og.width} by ${og.height}`)
for (const file of ['install.md', '_headers', 'llms.txt', 'robots.txt', 'sitemap.xml', 'icon.svg', 'icon-192.png', 'apple-touch-icon.png', 'theme.js', 'licenses.txt'])
  check(existsSync(join(dist, file)) && statSync(join(dist, file)).size > 0, `dist/${file} is missing or empty`)

const files = (folder) => readdirSync(folder, { withFileTypes: true }).flatMap((entry) =>
  ['node_modules', 'out'].includes(entry.name) ? [] : entry.isDirectory() ? files(join(folder, entry.name)) : [join(folder, entry.name)])
const PRIVATE = ['strimi', 'cc'].join('.')
for (const file of files(root).filter((file) => ['', '.css', '.html', '.js', '.json', '.md', '.mjs', '.svg', '.ts', '.tsx', '.txt', '.xml'].includes(extname(file)))) {
  const text = readFileSync(file, 'utf8')
  const name = file.slice(root.length + 1)
  check(!/[\u2013\u2014]|&[mn]dash;/.test(text), `${name} has a long dash`)
  check(!text.includes(PRIVATE), `${name} names a private address`)
  if (name.startsWith('dist/')) check(!/\{\{[A-Z]+\}\}|<!--\w+-->/.test(text), `${name} has a place that was not filled in`)
}

const FREE = /^(MIT|Apache-2\.0|ISC|0BSD|BSD-[23]-Clause)( OR .+)?$/
for (const [name, { license, link }] of Object.entries(JSON.parse(read('package-lock.json')).packages))
  if (name && !link) check(FREE.test(license ?? ''), `${name} is under ${license}`)

const headers = Object.fromEntries(rules(read('dist/_headers')).map((rule) => [rule.path, Object.fromEntries(rule.headers)]))
check(headers['/*']?.['Content-Security-Policy']?.startsWith("default-src 'none'; script-src 'self';"), 'The content policy is not strict')
check(headers['/assets/*']?.['Cache-Control']?.includes('immutable'), 'Assets are not kept')
check(headers['/install.md']?.['Content-Type']?.startsWith('text/markdown'), 'install.md is not sent as Markdown')

const html = read('dist/index.html')
for (const part of ['<link rel="canonical"', 'type="text/markdown" href="/install.md"', 'property="og:image"', 'name="twitter:card" content="summary_large_image"', '<h1>'])
  check(html.includes(part), `index.html has no ${part}`)

// What people see.
const site = await serve(dist)
const VIEWS = { desktop: { width: 1440, height: 900 }, mobile: { width: 390, height: 844 } }
const SCENES = ['hero', 'watch', 'share', 'request', 'disk', 'tv']

/** Text that is too faint for its background, on plain surfaces. Words on a picture are looked at by eye. */
const faint = () => {
  const channels = (colour) => (colour.match(/[\d.]+/g) ?? []).map(Number)
  const light = ([r, g, b]) => [r, g, b].map((v) => (v /= 255) <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4).reduce((sum, v, i) => sum + v * [0.2126, 0.7152, 0.0722][i], 0)
  const found = []
  for (const element of document.querySelectorAll('body *')) {
    if (![...element.childNodes].some((node) => node.nodeType === 3 && node.data.trim()) || !element.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue
    if (element.closest('.picture, .player, .request-head, .themes, button:disabled, [data-gone]')) continue
    let behind = element
    while (behind && (channels(getComputedStyle(behind).backgroundColor)[3] ?? 1) < 0.9) behind = behind.parentElement
    const style = getComputedStyle(element)
    const [a, b] = [light(channels(style.color)), light(channels(getComputedStyle(behind ?? document.body).backgroundColor))].sort((x, y) => y - x)
    const ratio = (a + 0.05) / (b + 0.05)
    if (ratio < (parseFloat(style.fontSize) >= 24 ? 3 : 4.5)) found.push(`"${element.textContent.trim().slice(0, 30)}" ${ratio.toFixed(1)}`)
  }
  return found
}

async function visit(browser, engine, view, theme) {
  const where = `${engine} ${view} ${theme}`
  const say = (good, what) => check(good, `${where}: ${what}`)
  const phone = view === 'mobile'
  const context = await browser.newContext({ viewport: VIEWS[view], deviceScaleFactor: phone ? 2 : 1, hasTouch: phone, reducedMotion: 'reduce', colorScheme: theme === 'dark' ? 'light' : 'dark' })
  const page = await context.newPage()
  page.setDefaultTimeout(10_000)
  page.on('console', (message) => ['error', 'warning'].includes(message.type()) && say(false, `console: ${message.text()}`))
  page.on('pageerror', (error) => say(false, `page error: ${error.message}`))
  page.on('requestfailed', (request) => say(false, `failed: ${request.url()}`))
  page.on('request', (request) => say(/^(data|blob):/.test(request.url()) || request.url().startsWith(`${site.url}/`), `asked another site: ${request.url()}`))
  page.on('response', (response) => say(response.status() < 400, `${response.status()} for ${response.url()}`))

  const shot = async (name, part) => {
    const path = join(shots, `${view}-${theme}-${engine}-${name}.png`)
    await (part ? part.screenshot({ path }) : page.screenshot({ path }))
  }
  const ready = () => page.evaluate(async () => {
    document.querySelectorAll('img').forEach((image) => (image.loading = 'eager'))
    await Promise.all([document.fonts.ready, ...[...document.images].map((image) => image.decode())])
  })
  const themed = () => page.evaluate(() => document.documentElement.dataset.theme)

  try {
    // The device asks for the other theme, so this shows that a choice wins and is kept.
    await page.goto(site.url)
    const button = page.getByRole('button', { name: theme === 'dark' ? 'Dark' : 'Light', exact: true })
    await button.click()
    say((await themed()) === theme, 'the theme button does nothing')
    await page.reload()
    say((await themed()) === theme, 'the theme is forgotten')
    say((await button.getAttribute('aria-pressed')) === 'true', 'the theme button does not show what is on')
    await ready()

    const wide = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)
    say(wide <= 0, `${wide} px too wide`)
    say((await page.locator('[data-scene]').count()) === SCENES.length, 'a scene is missing')
    const small = await page.evaluate(() => [...document.querySelectorAll('button, input, .bar a, .button, footer nav a')]
      .filter((element) => element.checkVisibility()).map((element) => [element.getBoundingClientRect(), element.textContent || element.getAttribute('aria-label')])
      .filter(([box]) => box.height < 43.9 || box.width < 43.9).map(([box, name]) => `${name} ${Math.round(box.width)}x${Math.round(box.height)}`))
    say(!small.length, `too small to tap: ${small.join(', ')}`)
    const dim = await page.evaluate(faint)
    say(!dim.length, `too faint: ${dim.join(', ')}`)

    await shot('top')
    await shot('hero', page.locator('[data-scene="hero"]'))
    for (const part of ['watch', 'share', 'request', 'tv', 'install']) await shot(part, page.locator(`#${part}`))

    const scene = (name) => page.locator(`[data-scene="${name}"]`)
    const press = (name, label) => scene(name).getByRole('button', { name: label, exact: true }).click()
    const sees = async (name, text) => {
      await scene(name).getByText(text, { exact: false }).first().waitFor({ state: 'visible' }).catch(() => say(false, `${name} never says "${text}"`))
    }
    const step = async (name, want) => say((await scene(name).getAttribute('data-step')) === want, `${name} is not at "${want}"`)

    const hero = scene('hero')
    await hero.locator('.player').getByRole('button', { name: 'Play', exact: true }).click()
    say((await hero.getAttribute('data-playing')) !== null, 'the hero does not play')
    await hero.locator('.player').getByRole('button', { name: 'Pause', exact: true }).click()
    const scrub = hero.getByRole('slider')
    const before = await scrub.inputValue()
    await scrub.press('ArrowRight')
    say(Number(await scrub.inputValue()) > Number(before), 'the hero cannot be moved')
    if (!phone) {
      await hero.getByRole('button', { name: 'Play Harbour Lights' }).click()
      say((await hero.locator('.chrome-title').textContent())?.startsWith('Harbour Lights'), 'another film does not open')
    }

    await press('watch', 'Plain')
    const words = scene('watch').locator('.stage')
    const sizes = []
    for (const size of ['S', 'M', 'L', 'XL']) {
      await press('watch', size)
      sizes.push(await words.evaluate((element) => parseFloat(getComputedStyle(element).fontSize)))
    }
    say(sizes.every((size, at) => !at || size > sizes[at - 1]), `the sizes do not grow: ${sizes.join(', ')}`)
    await shot('watch-plain', scene('watch'))
    await press('watch', 'English')
    say((await words.locator('p').count()) === 1, 'English sound keeps the spoken lines on')
    await press('watch', 'Styled')
    say((await scene('watch').getByRole('img').getAttribute('aria-label')) === 'Night ferry. Boarding here', 'the sign is not kept with English sound')
    const drawn = await scene('watch').locator('canvas').evaluate((canvas) => canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data.some((value) => value))
    say(drawn, 'the styled subtitles are not drawn')
    await shot('watch-english', scene('watch'))
    await press('watch', 'Japanese')

    await press('share', 'Remove')
    await sees('share', 'Kemi no longer has access')
    await step('share', 'out')
    await shot('share-revoked', scene('share'))
    await press('share', 'Invite Kemi again')
    await sees('share', 'It works once')
    await shot('share-invited', scene('share'))
    await press('share', 'Join with a passkey')
    await step('share', 'in')
    await page.getByRole('button', { name: 'Friends see' }).click()
    say((await page.getByText('Added by Kemi').getAttribute('aria-hidden')) === 'true', 'friends see who asked')

    await press('request', 'Again')
    await sees('request', 'Getting it')
    await press('disk', 'Put it back')
    await shot('disk-full', scene('disk'))
    await scene('disk').getByRole('button', { name: /clean|make room/i }).click()
    await scene('disk').getByRole('button', { name: 'Put it back' }).waitFor()

    await press('tv', 'Sign in this device')
    await step('tv', 'on')
    await shot('tv-on', scene('tv'))
    await press('tv', 'Try another TV')
    await shot('tv-store', scene('tv'))
    await press('tv', 'No, I do not')
    await shot('tv-which', scene('tv'))
    await press('tv', 'Roku')
    await sees('tv', 'Install Moonfin')

    await page.getByRole('tab', { name: 'Hand it to an agent' }).click()
    say(await page.locator('blockquote').isVisible(), 'the prompt does not show')
    await shot('install-agent', page.locator('.install'))
    await page.getByRole('button', { name: 'Copy prompt' }).click()
    await page.locator('#panel-agent [data-on]', { hasText: 'Copied' }).waitFor()
    say((await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)) <= 0, 'too wide after everything was pressed')
  } catch (error) {
    say(false, error.message.split('\n').slice(0, 4).join(' '))
  }
  await context.close()
}

/** With movement allowed, each scene plays its own steps once it is seen, and ends where the still picture is. */
async function watchStories(browser, engine) {
  const context = await browser.newContext({ viewport: VIEWS.desktop, reducedMotion: 'no-preference' })
  const page = await context.newPage()
  page.on('pageerror', (error) => check(false, `${engine} moving: ${error.message}`))
  await page.goto(site.url)
  const until = (test, what) => page.waitForFunction(test, null, { timeout: 15_000 }).catch(() => check(false, `${engine} moving: ${what}`))
  await until(() => document.querySelector('[data-scene="hero"]').hasAttribute('data-playing'), 'the hero never starts')
  for (const [name, first, last] of [['share', 'before', 'in'], ['tv', 'store', 'code']]) {
    const scene = page.locator(`[data-scene="${name}"]`)
    check((await scene.getAttribute('data-step')) === first, `${engine} moving: ${name} does not start at the beginning`)
    await scene.scrollIntoViewIfNeeded()
    await scene.evaluate((element) => element.scrollIntoView({ block: 'center', behavior: 'instant' }))
    await page.waitForFunction(([id, step]) => document.querySelector(`[data-scene="${id}"]`).dataset.step === step, [name, last], { timeout: 15_000 })
      .catch(() => check(false, `${engine} moving: ${name} never gets to the end`))
  }
  await context.close()
}

await Promise.all(ENGINES.map(async ([engine, kind]) => {
  const browser = await kind.launch()
  await Promise.all([watchStories(browser, engine), ...Object.keys(VIEWS).flatMap((view) => ['dark', 'light'].map((theme) => visit(browser, engine, view, theme)))])
  await browser.close()
}))
await site.close()

if (wrong.length) {
  console.error(`\n${wrong.map((line) => `FAIL  ${line}`).join('\n')}`)
  process.exit(1)
}
console.log(`Passed in ${ENGINES.map(([name]) => name).join(' and ')}, on a desk and a phone, dark and light.\n${readdirSync(shots).length} pictures are in site/out/screenshots`)
