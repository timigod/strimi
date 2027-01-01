/**
 * Builds the page and looks at it the way people will: Chromium and WebKit, a desk and four phones, dark
 * and light. Every scene is worked by hand, and pictures of every state go to out/screenshots.
 *
 * `npm run verify -- webkit` looks with one of them only.
 */
import { execFileSync } from 'node:child_process'
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync } from 'node:fs'
import { extname, join, resolve } from 'node:path'
import { chromium, webkit } from 'playwright'
import { PNG } from 'pngjs'
import { rules, serve } from './serve.mjs'
import { guide } from './guide.mjs'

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
for (const file of ['install/index.html', 'install.md', '_headers', 'llms.txt', 'robots.txt', 'sitemap.xml', 'icon.svg', 'icon-192.png', 'apple-touch-icon.png', 'theme.js', 'licenses.txt'])
  check(existsSync(join(dist, file)) && statSync(join(dist, file)).size > 0, `dist/${file} is missing or empty`)

const files = (folder) => readdirSync(folder, { withFileTypes: true }).flatMap((entry) =>
  ['node_modules', 'out'].includes(entry.name) ? [] : entry.isDirectory() ? files(join(folder, entry.name)) : [join(folder, entry.name)])
const PRIVATE = ['strimi', 'cc'].join('.')
// Put together here, so that this file passes too.
const OLD_NAMES = new RegExp(`\\b(${['Ke' + 'mi', 'A' + 'da'].join('|')})\\b`, 'i')
for (const file of files(root).filter((file) => ['', '.css', '.html', '.js', '.json', '.md', '.mjs', '.svg', '.ts', '.tsx', '.txt', '.xml'].includes(extname(file)))) {
  const text = readFileSync(file, 'utf8')
  const name = file.slice(root.length + 1)
  check(!/[\u2013\u2014]|&[mn]dash;/.test(text), `${name} has a long dash`)
  check(!text.includes(PRIVATE), `${name} names a private address`)
  check(!OLD_NAMES.test(text), `${name} has an old sample name`)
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
const markdown = read('public/install.md').replaceAll('{{REPO}}', 'https://github.com/timigod/strimi')
const readme = read('../README.md')
check(!OLD_NAMES.test(readme), 'README has an old sample name')
const { commands } = guide(markdown)
for (const [step, command] of Object.entries(commands))
  check(readme.includes(command), `README setup differs at ${step}`)
check(commands.settings.includes('install -m 600 /dev/null .env && cat > .env'), 'settings must be private before the first write')
check(!markdown.includes('./data:/data') && markdown.includes('strimi-data:/data'), 'setup must keep the image-owned volume')
for (const fact of ['who shared it or whether it is in your library', 'five unwatched requests', 'who requested each title', 'prepares the next season'])
  check(markdown.includes(fact) && readme.includes(fact), `The guide or README lost "${fact}"`)
for (const paragraph of ['After the grace period,', 'Remove a friend to end']) {
  const warning = markdown.split('\n').find((line) => line.startsWith(paragraph))
  for (const [where, source] of Object.entries({ readme, guide: read('dist/install/index.html'), summary: read('dist/llms.txt') }))
    check(warning && source.includes(warning), `${where} differs from the guide on "${paragraph}"`)
}
for (const part of ['<link rel="canonical"', 'type="text/markdown" href="/install.md"', 'property="og:image"', 'name="twitter:card" content="summary_large_image"', '<h1>'])
  check(html.includes(part), `index.html has no ${part}`)

// The home page says what Strimi does. The fine print is in the guide, and stays there.
const HOME = html.replace(/<(script|style)[^>]*>.*?<\/\1>/gs, ' ').replace(/<[^>]+>/g, ' ').replace(/\s+/g, ' ')
for (const caveat of ['before 2021', '2021 or later', 'TMDB ID', 'post-credits', 'five-slot', 'device slot', 'admin API', 'gzip', 'RFC', 'manually linked', 'Tell me', 'cannot identify'])
  check(!HOME.includes(caveat), `The home page has fine print: "${caveat}"`)
for (const [caveat, where] of Object.entries({ 'made before 2021': markdown, 'five counted device slots': markdown, 'private admin API': markdown, 'cannot identify the audio language': markdown, 'short post-credits scenes': readme, 'TMDB ID': readme }))
  check(where.includes(caveat), `The guide or README lost "${caveat}"`)
check(!/\bin (\w+ )?minutes\b/i.test(HOME), 'The home page promises a time')
// Lines that were tried and thrown out. None of them comes back.
for (const gone of ['Docker or a coding agent', 'instead of five services', 'Strimi includes none', 'not a password', 'lightweight binary'])
  check(!HOME.includes(gone), `The home page says "${gone}" again`)
// Five sections, one headline each, and every headline is about what is under it.
const HEADLINES = {
  friends: 'Friends get in with a link.',
  requests: 'Friends ask for a title. It shows up.',
  tv: 'Watch on TV with a six-digit code.',
  small: 'One small program.',
  install: 'Install it.',
}
const sections = [...html.matchAll(/<section id="([^"]+)".*?<h2>(.+?)<\/h2>/gs)].map(([, id, text]) => [id, text.replace(/<[^>]+>/g, '')])
check(JSON.stringify(sections) === JSON.stringify(Object.entries(HEADLINES)), `The sections are ${JSON.stringify(sections)}`)
check((html.match(/<h2>/g) ?? []).length === sections.length, 'There is a headline too many')
// A line under a headline has to carry a fact. No section gets a second paragraph in another color.
for (const [id, most] of Object.entries({ friends: 0, requests: 1, tv: 1, small: 1, install: 2 })) {
  const words = new RegExp(`<section id="${id}".*?</section>`, 's').exec(html)?.[0].match(/<div class="words">.*?<\/div>/s)?.[0] ?? ''
  const lines = (words.match(/<p[ >]/g) ?? []).length + (id === 'small' ? 1 : 0)
  check(lines <= most, `#${id} has ${lines} lines under its headline`)
}
// The numbers come from the benchmarks.
const { shellGzipBytes, server: measured } = JSON.parse(read('../bench/baselines/scorecard.json'))
for (const fact of [`${measured.binaryMiB.toFixed(1)} MiB The whole program`, `${measured.idleRssMiB.toFixed(1)} MiB Memory when idle`, `${measured.coldStartMs.median.toFixed(0)} ms To start`, `${(shellGzipBytes.total / 1024).toFixed(1)} KiB First visit download`])
  check(HOME.includes(fact), `The home page does not say "${fact}"`)
// What the scenes say is what the app and the server say.
const said = (path, words) => check(readFileSync(join(root, '..', path), 'utf8').includes(words), `${path} no longer says "${words}"`)
said('apps/web/src/pages/invite.tsx', 'You are invited')
said('apps/web/src/pages/invite.tsx', 'Join with a passkey')
said('apps/web/src/pages/invite.tsx', 'You sign in with your face, your finger or your screen lock. There is no password.')
said('apps/web/src/pages/manage.tsx', 'It works once, and is only shown now.')
said('apps/web/src/pages/manage.tsx', 'no longer has access')
said('apps/web/src/pages/title.tsx', 'episodes are ready')
said('apps/web/src/pages/title.tsx', 'Add to Strimi')
said('apps/web/src/ui/connecting.tsx', 'It is signed in')
said('crates/strimi-server/src/connect_guides.json', '"label": "Enter your 6-digit code"')
said('crates/strimi-server/src/connect_guides.json', '"button": "Sign in this device"')
said('crates/strimi-server/src/connect_guides.json', 'Strimi plays through a free app on your TV.')
for (const name of ['Hannah', 'Claire', 'Sam']) check(HOME.includes(name) || read('src/scenes/Friends.tsx').includes(name), `${name} is missing`)
for (const id of ['disk-cleanup', 'find-your-user-id']) check(html.includes(`href="/install#${id}"`) || read('src/Install.tsx').includes(`href="/install#${id}"`), `Nothing leads to /install#${id}`)
const anchors = [...read('dist/install/index.html').matchAll(/id="([^"]+)"/g)].map(([, id]) => id)
for (const [, id] of html.matchAll(/href="\/install#([^"]+)"/g)) check(anchors.includes(id), `/install has no #${id}`)
const bare = (text) => text?.replace(/<\/?span[^>]*>/g, '')
const headline = bare(/<h1>(.+?)<\/h1>/.exec(html)?.[1])?.replace(/\.$/, '')
for (const [where, text] of Object.entries({ title: /<title>[^<]+/.exec(html)?.[0], 'og.mjs': bare(read('scripts/og.mjs')), readme }))
  check(headline && text?.includes(headline), `${where} has another headline`)
// The mark is the aperture, everywhere it is drawn.
const APERTURE = 'M1 11.7V5.6C1 2.7 3 1 6 1h25'
for (const [where, text] of Object.entries({ 'index.html': html, 'install/index.html': read('dist/install/index.html'), 'og.mjs': read('scripts/og.mjs') }))
  check(text.includes(APERTURE), `${where} does not draw the aperture`)

// What people see.
const site = await serve(dist)
const VIEWS = { desktop: { width: 1440, height: 900 }, 'mobile-320': { width: 320, height: 568 }, 'mobile-360': { width: 360, height: 800 }, 'mobile-390': { width: 390, height: 844 }, 'mobile-430': { width: 430, height: 932 } }
const SCENES = ['hero', 'friends', 'request', 'tv']

/** Text that is too faint for its background, on plain surfaces. Words on a picture are looked at by eye. */
const faint = () => {
  const channels = (color) => (color.match(/[\d.]+/g) ?? []).map(Number)
  const light = ([r, g, b]) => [r, g, b].map((v) => (v /= 255) <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4).reduce((sum, v, i) => sum + v * [0.2126, 0.7152, 0.0722][i], 0)
  const found = []
  for (const element of document.querySelectorAll('body *')) {
    if (![...element.childNodes].some((node) => node.nodeType === 3 && node.data.trim()) || !element.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue
    if (element.closest('.player, .request-top, .glass')) continue
    let behind = element
    while (behind && (channels(getComputedStyle(behind).backgroundColor)[3] ?? 1) < 0.9) behind = behind.parentElement
    const style = getComputedStyle(element)
    const [a, b] = [light(channels(style.color)), light(channels(getComputedStyle(behind ?? document.body).backgroundColor))].sort((x, y) => y - x)
    const ratio = (a + 0.05) / (b + 0.05)
    if (ratio < (parseFloat(style.fontSize) >= 24 ? 3 : 4.5)) found.push(`"${element.textContent.trim().slice(0, 30)}" ${ratio.toFixed(1)}`)
  }
  return found
}

/** Words that are cut off by a box around them or by the screen, or too small to read. */
const cramped = () => {
  const found = new Set()
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT)
  while (walker.nextNode()) {
    const [node, element] = [walker.currentNode, walker.currentNode.parentElement]
    // Code scrolls sideways, and so does a row of titles on a phone.
    if (!node.data.trim() || element.closest('.command, .hero .rail') || !element.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue
    const name = `"${node.data.trim().slice(0, 30)}"`
    const size = parseFloat(getComputedStyle(element).fontSize)
    if (size < 12) found.add(`${name} is ${size.toFixed(1)} px`)
    const range = document.createRange()
    range.selectNodeContents(node)
    const box = range.getBoundingClientRect()
    if (box.left < -0.5 || box.right > innerWidth + 0.5) found.add(`${name} leaves the screen`)
    for (let around = element; around && around !== document.body; around = around.parentElement) {
      const style = getComputedStyle(around)
      if (style.overflowX === 'visible' && style.overflowY === 'visible') continue
      const edge = around.getBoundingClientRect()
      if (box.left < edge.left - 1 || box.right > edge.right + 1 || box.top < edge.top - 1 || box.bottom > edge.bottom + 1) found.add(`${name} is cut off by .${around.className}`)
    }
  }
  return [...found]
}

/** Things that lie on top of each other: two blocks of words in one scene, or a scene that leaves its section. */
const crowded = () => {
  const found = []
  const boxes = (selector) => [...document.querySelectorAll(selector)].filter((element) => element.checkVisibility()).map((element) => [element, element.getBoundingClientRect()])
  const meet = (a, b) => a.left < b.right - 1 && b.left < a.right - 1 && a.top < b.bottom - 1 && b.top < a.bottom - 1
  for (const section of document.querySelectorAll('main > section')) {
    const edge = section.getBoundingClientRect()
    for (const [element, box] of boxes('[data-scene], .words, .numbers, .specs, .install').filter(([element]) => section.contains(element)))
      if (box.left < edge.left - 1 || box.right > edge.right + 1 || box.bottom > edge.bottom + 1) found.push(`.${element.className} leaves its section`)
  }
  for (const scene of document.querySelectorAll('[data-scene]')) {
    const parts = boxes('h3, p, li, .button, .digits, .people li > i').filter(([element]) => scene.contains(element) && !element.closest('.sheet') && !element.matches('.toast'))
    for (const [one, a] of parts) for (const [two, b] of parts)
      if (one !== two && !one.contains(two) && !two.contains(one) && one.compareDocumentPosition(two) & 4 && meet(a, b)) found.push(`"${one.textContent.trim().slice(0, 20)}" lies on "${two.textContent.trim().slice(0, 20)}"`)
  }
  return found
}

/** Letters in circles that are not in the middle of them. */
const uneven = () => [...document.querySelectorAll('.people li > i')].filter((circle) => circle.checkVisibility()).flatMap((circle) => {
  const range = document.createRange()
  range.selectNodeContents(circle.querySelector('b'))
  const [outer, inner] = [circle.getBoundingClientRect(), range.getBoundingClientRect()]
  const off = Math.max(Math.abs(outer.x + outer.width / 2 - inner.x - inner.width / 2), Math.abs(outer.y + outer.height / 2 - inner.y - inner.height / 2))
  if (Math.abs(outer.width - 44) > 0.5 || Math.abs(outer.height - 44) > 0.5) return [`${circle.textContent} is ${outer.width}x${outer.height}`]
  return off > 1.5 ? [`${circle.textContent} by ${off.toFixed(1)} px`] : []
})

async function visit(browser, engine, view, theme) {
  const where = `${engine} ${view} ${theme}`
  const say = (good, what) => check(good, `${where}: ${what}`)
  const phone = view !== 'desktop'
  const context = await browser.newContext({ viewport: VIEWS[view], deviceScaleFactor: phone ? 2 : 1, hasTouch: phone, reducedMotion: 'reduce', colorScheme: theme === 'dark' ? 'light' : 'dark' })
  const page = await context.newPage()
  page.setDefaultTimeout(40_000)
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
    await page.getByRole('button', { name: `Use the ${theme} theme`, exact: true }).click()
    say((await themed()) === theme, 'the theme button does nothing')
    await page.reload()
    say((await themed()) === theme, 'the theme is forgotten')
    const nextLabel = `Use the ${theme === 'dark' ? 'light' : 'dark'} theme`
    await page.getByRole('button', { name: nextLabel, exact: true }).waitFor({ timeout: 5000 })
    say((await page.locator('.flip').getAttribute('aria-label')) === nextLabel, 'the theme button does not say where it goes')
    await ready()

    say((await page.locator('[data-scene]').count()) === SCENES.length, 'a scene is missing')
    const taps = async (when) => {
      const small = await page.evaluate(() => [...document.querySelectorAll('button, input, .bar a, .button, footer nav a')]
        .filter((element) => element.checkVisibility()).map((element) => [element.getBoundingClientRect(), element.textContent || element.getAttribute('aria-label')])
        .filter(([box]) => box.height < 43.9 || box.width < 43.9).map(([box, name]) => `${name} ${Math.round(box.width)}x${Math.round(box.height)}`))
      say(!small.length, `${when}, too small to tap: ${small.join(', ')}`)
    }
    const clear = async (when) => {
      const dim = await page.evaluate(faint)
      say(!dim.length, `${when}, too faint: ${dim.join(', ')}`)
      const off = await page.evaluate(uneven)
      say(!off.length, `${when}, off center: ${off.join(', ')}`)
      const wide = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)
      say(wide <= 0, `${when}, ${wide} px too wide`)
      const cut = await page.evaluate(cramped)
      say(!cut.length, `${when}, cramped: ${cut.join(', ')}`)
      const piled = await page.evaluate(crowded)
      say(!piled.length, `${when}, crowded: ${piled.join(', ')}`)
      await taps(when)
    }
    say(await page.locator('.command pre').evaluateAll((blocks) => blocks.every((block) =>
      getComputedStyle(block).whiteSpace === 'pre' && getComputedStyle(block).overflowX === 'auto'
      && parseFloat(getComputedStyle(block.querySelector('code')).fontSize) >= 12)), 'setup commands wrap or are too small')
    say((await page.locator('.numbers li').count()) === 4, 'a number is missing')
    say((await page.locator('.specs dt').allTextContents()).join() === 'Media server,Privacy,Requests,Disk cleanup', 'the facts under the numbers have changed')
    // One color for the words under a headline, in every section.
    const colors = await page.locator('main section .words > p, .opening > .bounds > p').evaluateAll((lines) => [...new Set(lines.map((line) => getComputedStyle(line).color))])
    say(colors.length === 1, `the lines under the headlines have ${colors.length} colors`)
    await clear('at first')
    if (phone) {
      const high = await page.locator('header').evaluate((element) => element.getBoundingClientRect().height)
      say(high <= 60, `the header is ${high} px high`)
    }

    await shot('top')
    await page.screenshot({ path: join(shots, `${view}-${theme}-${engine}-page.png`), fullPage: true })
    for (const part of Object.keys(HEADLINES)) await shot(part, page.locator(`#${part}`))

    const scene = (name) => page.locator(`[data-scene="${name}"]`)
    const press = (name, label) => scene(name).getByRole('button', { name: label, exact: true }).click()
    const sees = async (name, text) => {
      await scene(name).getByText(text, { exact: false }).first().waitFor({ state: 'visible' }).catch(() => say(false, `${name} never says "${text}"`))
    }
    const step = async (name, want) => say((await scene(name).getAttribute('data-step')) === want, `${name} is not at "${want}"`)
    /** Checks a state, and keeps a picture of it. */
    const state = async (name, part = name.split('-')[0]) => {
      await clear(name)
      await shot(name, scene(part))
    }

    // Home, then the player behind a card, then Home again.
    const hero = scene('hero')
    say((await hero.getAttribute('data-view')) === 'home', 'the opening does not start on Home')
    await shot('hero-home', hero)
    await hero.getByRole('button', { name: 'Play Harbor Lights' }).click()
    say((await hero.getAttribute('data-view')) === 'player' && (await hero.getAttribute('data-playing')) !== null, 'a card does not open the player')
    say((await hero.locator('.now').textContent())?.startsWith('Harbor Lights'), 'the player shows another film')
    await hero.getByRole('button', { name: 'Pause', exact: true }).click()
    say((await hero.getAttribute('data-playing')) === null, 'the player cannot be paused')
    const scrub = hero.getByRole('slider')
    const before = await scrub.inputValue()
    await scrub.press('ArrowRight')
    say(Number(await scrub.inputValue()) > Number(before), 'the player cannot be moved')
    await state('hero-player')
    await hero.getByRole('button', { name: 'Back to Home' }).click()
    say((await hero.getAttribute('data-view')) === 'home', 'the player has no way back')

    // A friend: the link, the way in, and the way out. One phone at a time.
    await step('friends', 'in')
    say((await scene('friends').locator('.phone').count()) === 1, 'more than one phone shows at a time')
    const moments = scene('friends').locator('.moments button')
    say((await moments.count()) === 3 && (await moments.nth(1).getAttribute('aria-pressed')) === 'true', 'the three moments are not there')
    await moments.nth(0).click()
    await step('friends', 'link')
    await sees('friends', "Hannah's invite")
    await state('friends-link')
    await press('friends', 'Send it')
    await step('friends', 'invited')
    await sees('friends', 'You are invited')
    await state('friends-invited')
    await press('friends', 'Join with a passkey')
    await step('friends', 'in')
    await state('friends-in')
    await moments.nth(2).click()
    await step('friends', 'friends')
    say((await scene('friends').locator('.people li > i:visible').allTextContents()).join('') === 'HCS', 'a friend is missing from the list')
    await state('friends-list')
    await press('friends', 'Remove')
    await step('friends', 'removed')
    await sees('friends', 'Hannah no longer has access')
    say((await scene('friends').locator('.people li > i:visible').allTextContents()).join('') === 'CS', 'Hannah is still in the list')
    await state('friends-removed')
    await press('friends', 'Invite a friend')
    await step('friends', 'link')
    say((await scene('friends').locator('.phone').count()) === 1, 'more than one phone shows at a time')

    // A title nobody has, and its episodes arriving in order.
    await press('request', 'Start over')
    await step('request', 'missing')
    await sees('request', 'Not here yet')
    await state('request-missing')
    await press('request', 'Add to Strimi')
    await sees('request', 'On its way')
    await state('request-coming')
    await sees('request', 'episodes are ready')
    say((await scene('request').locator('.episodes [data-ready]').count()) < 5, 'every episode arrives at once')
    await state('request-ready')

    // The code on the TV, typed into Strimi.
    await press('tv', 'Start over')
    await step('tv', 'code')
    await sees('tv', 'Enter your 6-digit code')
    await state('tv-code')
    await press('tv', 'Sign in this device')
    await step('tv', 'on')
    await sees('tv', 'It is signed in')
    await state('tv-on')

    const tabs = page.getByRole('tab')
    say((await tabs.allTextContents()).join() === 'With a coding agent,By hand' && (await tabs.first().getAttribute('aria-selected')) === 'true', 'the coding agent is not the first choice')
    say(await page.locator('blockquote').isVisible() && !await page.locator('.steps').isVisible(), 'the prompt does not show first')
    await page.getByRole('button', { name: 'Copy prompt' }).click()
    await page.locator('#panel-agent [data-on]', { hasText: 'Copied' }).waitFor()
    say((await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)) <= 0, 'too wide after everything was pressed')

    await page.getByRole('tab', { name: 'By hand' }).click()
    await clear('by hand')
    const under = await page.locator('.command').evaluateAll((all) => all.filter((one) => one.checkVisibility() && one.querySelector('pre').getBoundingClientRect().bottom > one.querySelector('button').getBoundingClientRect().top + 0.5).length)
    say(!under, 'a Copy button lies on the code')
    await shot('install-by-hand', page.locator('#install'))
    const setup = await page.locator('.steps pre code').allTextContents()
    say((await page.locator('a[href="/install"]').count()) === 3, 'missing HTML installation links')
    await page.getByRole('link', { name: 'your Jellyfin user ID' }).click()
    await page.waitForURL(`${site.url}/install#find-your-user-id`)
    await ready()
    say(await themed() === theme, 'guide theme differs')
    const guide = await page.evaluate(() => {
      const target = document.querySelector('h3:target')
      const rect = target?.getBoundingClientRect()
      const labels = [...document.querySelectorAll('main *, header *')].filter((element) =>
        [...element.childNodes].some((node) => node.nodeType === 3 && node.data.trim()))
      return {
        reached: document.contentType === 'text/html' && target?.id === 'find-your-user-id'
          && rect.top >= 0 && rect.bottom <= innerHeight && scrollY > 0,
        ids: [...document.querySelectorAll('main :is(h1, h2, h3, h4, h5, h6)')].every((h) => h.id && document.getElementById(h.id) === h),
        width: document.documentElement.scrollWidth - innerWidth,
        size: Math.min(...labels.map((element) => parseFloat(getComputedStyle(element).fontSize))),
        blocks: [...document.querySelectorAll('pre')].map((block) => block.textContent.trim()),
      }
    })
    say(guide.reached && guide.ids, 'guide heading missing or outside viewport')
    say(guide.width <= 0 && guide.size >= 12, `guide is ${guide.width}px too wide or has ${guide.size}px text`)
    say(setup.length === 3 && setup.every((block) => guide.blocks.includes(block)), 'setup and guide commands differ')
    await shot('guide-id')
    await page.goto(`${site.url}/install/`)
    say(await page.getByRole('heading', { name: 'Install Strimi', exact: true }).isVisible(), '/install/ is unavailable')
    say(await page.locator('header .wordmark').getAttribute('href') === '/', 'no way home from guide')
    await ready()
    await shot('guide')
    for (const file of ['install.md', 'llms.txt', 'og.png', 'licenses.txt']) {
      const answer = await page.request.get(`${site.url}/${file}`)
      say(answer.ok() && (await answer.body()).length > 0, `/${file} is unavailable`)
    }
  } catch (error) {
    say(false, error.message.split('\n').slice(0, 4).join(' '))
  }
  await context.close()
}

/** With movement allowed, each scene plays its own steps once it is seen, and ends where the still picture is. */
async function watchStories(browser, engine, view) {
  const where = `${engine} ${view} moving`
  const context = await browser.newContext({ viewport: VIEWS[view], hasTouch: view !== 'desktop', reducedMotion: 'no-preference' })
  const page = await context.newPage()
  page.on('pageerror', (error) => check(false, `${where}: ${error.message}`))
  await page.goto(site.url)
  for (const [name, first, last] of [['friends', 'link', 'in'], ['request', 'missing', 'ready'], ['tv', 'code', 'on']]) {
    const scene = page.locator(`[data-scene="${name}"]`)
    // The server renders the last step. With motion enabled, each scene rewinds on mount.
    await page.locator(`[data-scene="${name}"][data-step="${first}"]`).waitFor({ state: 'attached', timeout: 5000 })
      .catch(() => check(false, `${where}: ${name} does not start at the beginning`))
    await scene.evaluate((element) => element.scrollIntoView({ block: 'center', behavior: 'instant' }))
    await page.waitForFunction(([id, step]) => document.querySelector(`[data-scene="${id}"]`).dataset.step === step, [name, last], { timeout: 40_000 })
      .catch(() => check(false, `${where}: ${name} never gets to the end`))
    check((await page.locator('[data-scene="friends"] .phone').count()) === 1, `${where}: more than one phone shows at a time`)
  }
  const wide = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)
  check(wide <= 0, `${where}: ${wide} px too wide`)
  await context.close()
}

await Promise.all(ENGINES.map(async ([engine, kind]) => {
  const browser = await kind.launch()
  // A few pages at a time, so that a busy machine does not make them all late.
  const jobs = [...['desktop', 'mobile-390'].map((view) => () => watchStories(browser, engine, view)), ...Object.keys(VIEWS).flatMap((view) => ['dark', 'light'].map((theme) => () => visit(browser, engine, view, theme)))]
  await Promise.all(Array.from({ length: 3 }, async () => {
    for (let job = jobs.shift(); job; job = jobs.shift()) await job()
  }))
  await browser.close()
}))
await site.close()

if (wrong.length) {
  console.error(`\n${wrong.map((line) => `FAIL  ${line}`).join('\n')}`)
  process.exit(1)
}
console.log(`Passed in ${ENGINES.map(([name]) => name).join(' and ')}, on a desk and four phones, dark and light.\n${readdirSync(shots).length} pictures are in site/out/screenshots`)
