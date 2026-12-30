/**
 * Builds the page and looks at it the way people will: Chromium and WebKit, a desk and three phones, dark
 * and light. Every scene is worked by hand, and pictures of all of it go to out/screenshots.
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
const markdown = read('public/install.md').replaceAll('{{REPO}}', 'https://github.com/timigod/strimi')
const readme = read('../README.md')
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

// The home page sells. The fine print is in the guide, and stays there.
const HOME = html.replace(/<(script|style)[^>]*>.*?<\/\1>/gs, ' ').replace(/<[^>]+>/g, ' ')
for (const caveat of ['before 2021', '2021 or later', 'TMDB ID', 'post-credits', 'five-slot', 'device slot', 'admin API', 'KiB', 'manually linked', 'Tell me', 'cannot identify'])
  check(!HOME.includes(caveat), `The home page has fine print: "${caveat}"`)
for (const [caveat, where] of Object.entries({ 'made before 2021': markdown, 'five counted device slots': markdown, 'private admin API': markdown, 'cannot identify the audio language': markdown, 'short post-credits scenes': readme, 'TMDB ID': readme }))
  check(where.includes(caveat), `The guide or README lost "${caveat}"`)
const anchors = [...read('dist/install/index.html').matchAll(/id="([^"]+)"/g)].map(([, id]) => id)
for (const [, id] of html.matchAll(/href="\/install#([^"]+)"/g)) check(anchors.includes(id), `/install has no #${id}`)
const bare = (text) => text?.replace(/<\/?span[^>]*>/g, '')
const headline = bare(/<h1>(.+?)<\/h1>/.exec(html)?.[1])?.replace(/\.$/, '')
for (const [where, text] of Object.entries({ title: /<title>[^<]+/.exec(html)?.[0], 'og.mjs': bare(read('scripts/og.mjs')), readme }))
  check(headline && text?.includes(headline), `${where} has another headline`)

// What people see.
const site = await serve(dist)
const VIEWS = { desktop: { width: 1440, height: 900 }, 'mobile-320': { width: 320, height: 568 }, 'mobile-390': { width: 390, height: 844 }, 'mobile-430': { width: 430, height: 932 } }
const SCENES = ['hero', 'watch', 'share', 'request', 'tv']

/** Text that is too faint for its background, on plain surfaces. Words on a picture are looked at by eye. */
const faint = () => {
  const channels = (color) => (color.match(/[\d.]+/g) ?? []).map(Number)
  const light = ([r, g, b]) => [r, g, b].map((v) => (v /= 255) <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4).reduce((sum, v, i) => sum + v * [0.2126, 0.7152, 0.0722][i], 0)
  const found = []
  for (const element of document.querySelectorAll('body *')) {
    if (![...element.childNodes].some((node) => node.nodeType === 3 && node.data.trim()) || !element.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue
    if (element.closest('.picture, .player, .request-head, .themes')) continue
    let behind = element
    while (behind && (channels(getComputedStyle(behind).backgroundColor)[3] ?? 1) < 0.9) behind = behind.parentElement
    const style = getComputedStyle(element)
    const [a, b] = [light(channels(style.color)), light(channels(getComputedStyle(behind ?? document.body).backgroundColor))].sort((x, y) => y - x)
    const ratio = (a + 0.05) / (b + 0.05)
    if (ratio < (parseFloat(style.fontSize) >= 24 ? 3 : 4.5)) found.push(`"${element.textContent.trim().slice(0, 30)}" ${ratio.toFixed(1)}`)
  }
  return found
}

/** Words on a phone that are cut off by a box around them or by the screen, or too small to read. */
const cramped = () => {
  const found = new Set()
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT)
  while (walker.nextNode()) {
    const [node, element] = [walker.currentNode, walker.currentNode.parentElement]
    // Code scrolls sideways, and the name of a button that is only an icon is there for a screen reader.
    if (!node.data.trim() || element.closest('.command, .replay span') || !element.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue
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

/** Letters in circles that are not in the middle of them. */
const uneven = () => [...document.querySelectorAll('.friends li > i')].filter((circle) => circle.checkVisibility()).flatMap((circle) => {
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
    const button = page.getByRole('button', { name: phone ? 'Switch theme' : theme === 'dark' ? 'Dark' : 'Light', exact: true })
    await button.click()
    say((await themed()) === theme, 'the theme button does nothing')
    await page.reload()
    say((await themed()) === theme, 'the theme is forgotten')
    if (!phone) say((await button.getAttribute('aria-pressed')) === 'true', 'the theme button does not show what is on')
    await ready()

    const wide = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)
    say(wide <= 0, `${wide} px too wide`)
    say((await page.locator('[data-scene]').count()) === SCENES.length, 'a scene is missing')
    const taps = async (when) => {
      const small = await page.evaluate(() => [...document.querySelectorAll('button, input, .bar a, .button, footer nav a')]
        .filter((element) => element.checkVisibility()).map((element) => [element.getBoundingClientRect(), element.textContent || element.getAttribute('aria-label')])
        .filter(([box]) => box.height < 43.9 || box.width < 43.9).map(([box, name]) => `${name} ${Math.round(box.width)}x${Math.round(box.height)}`))
      say(!small.length, `${when}, too small to tap: ${small.join(', ')}`)
    }
    await taps('at first')
    const clear = async (when) => {
      const dim = await page.evaluate(faint)
      say(!dim.length, `${when}, too faint: ${dim.join(', ')}`)
      const off = await page.evaluate(uneven)
      say(!off.length, `${when}, off center: ${off.join(', ')}`)
      const wide = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)
      say(wide <= 0, `${when}, ${wide} px too wide`)
      const cut = phone ? await page.evaluate(cramped) : []
      say(!cut.length, `${when}, cramped: ${cut.join(', ')}`)
    }
    say((await page.locator('.friends li > i:visible').allTextContents()).join('') === 'KAB', 'missing avatar initials')
    say(await page.locator('.command pre').evaluateAll((blocks) => blocks.every((block) =>
      getComputedStyle(block).whiteSpace === 'pre' && getComputedStyle(block).overflowX === 'auto'
      && parseFloat(getComputedStyle(block.querySelector('code')).fontSize) >= 12)), 'setup commands wrap or are too small')
    say(await page.locator('.tabbar span').evaluateAll((labels) => labels.every((label) =>
      !label.checkVisibility() || parseFloat(getComputedStyle(label).fontSize) >= 12)), 'small phone tab labels')
    await clear('at first')
    if (phone) {
      const high = await page.locator('header').evaluate((element) => element.getBoundingClientRect().height)
      say(high <= 60, `the header is ${high} px high`)
    }

    await shot('top')
    await page.screenshot({ path: join(shots, `${view}-${theme}-${engine}-page.png`), fullPage: true })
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
    await hero.getByRole('button', { name: 'Play Harbor Lights' }).click()
    say((await hero.locator('.chrome-title').textContent())?.startsWith('Harbor Lights'), 'another film does not open')
    await hero.getByRole('button', { name: 'Pause Harbor Lights' }).click()
    say((await hero.getAttribute('data-playing')) === null, 'the film that plays cannot be paused in the row')
    await hero.getByRole('button', { name: 'Play Paper Satellites' }).click()
    await clear('with a long film')
    await shot('hero-other', hero)
    await hero.locator('.player').getByRole('button', { name: 'Pause', exact: true }).click()

    await press('watch', 'Plain')
    const words = scene('watch').locator('.stage')
    const sizes = []
    for (const size of ['S', 'M', 'L', 'XL']) {
      await press('watch', size)
      sizes.push(await words.evaluate((element) => parseFloat(getComputedStyle(element).fontSize)))
    }
    say(sizes.every((size, at) => !at || size > sizes[at - 1]), `the sizes do not grow: ${sizes.join(', ')}`)
    await clear('with large subtitles')
    await shot('watch-plain', scene('watch'))
    await press('watch', 'English')
    say((await words.locator('p').count()) === 1, 'English sound keeps the spoken lines on')
    await press('watch', 'Styled')
    say((await scene('watch').getByRole('img').getAttribute('aria-label')) === 'Night ferry. Boarding here', 'the sign is not kept with English sound')
    const drawn = await page.waitForFunction((canvas) => {
      if (!canvas || !canvas.width || !canvas.height) return false
      return canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data.some((value) => value)
    }, await scene('watch').locator('canvas').elementHandle(), { timeout: 2000 }).then(() => true, () => false)
    say(drawn, 'the styled subtitles are not drawn')
    await shot('watch-english', scene('watch'))
    await press('watch', 'Japanese')

    // A phone shows one of the two screens at a time.
    const turn = async (to, name) => {
      if (!phone) return
      await press('share', to)
      await clear(name)
      await shot(name, scene('share'))
    }
    await turn("Kemi's phone", 'share-kemi')
    await turn('Your screen', 'share-you')
    await press('share', 'Remove')
    await sees('share', 'Kemi is signed out of Strimi')
    await step('share', 'out')
    await clear('access revoked')
    await shot('share-revoked', scene('share'))
    await turn("Kemi's phone", 'share-kemi-out')
    await turn('Your screen', 'share-you-out')
    await press('share', 'Invite Kemi again')
    await sees('share', 'one-time link')
    await clear('invited')
    await shot('share-invited', scene('share'))
    await turn("Kemi's phone", 'share-kemi-invited')
    await press('share', 'Join with a passkey')
    await step('share', 'in')
    await turn('Your screen', 'share-you-in')
    await clear('joined again')

    await press('request', 'Replay')
    await sees('request', 'Downloading')
    await clear('downloading')
    await shot('request-downloading', scene('request'))
    await sees('request', 'S1 E1 ready')
    say((await scene('request').locator('.episodes [data-ready]').count()) < 5, 'every episode arrives at once')
    await sees('request', 'Start watching')

    await press('tv', 'Connect this TV')
    await step('tv', 'on')
    await clear('TV connected')
    await shot('tv-on', scene('tv'))
    await press('tv', 'Connect another TV')
    await clear('TV store')
    await shot('tv-store', scene('tv'))
    await press('tv', 'No, it is not listed')
    await sees('tv', 'Use a streaming stick')
    await clear('TV platform')
    await shot('tv-which', scene('tv'))
    await press('tv', 'Roku')
    await sees('tv', 'Install Moonfin')
    await press('tv', 'Back')
    await step('tv', 'which')
    await press('tv', 'Back')
    await step('tv', 'store')
    await press('tv', 'Yes, Google Play is listed')
    await step('tv', 'code')
    await press('tv', 'Back')
    await step('tv', 'store')

    const tabs = page.getByRole('tab')
    say((await tabs.allTextContents()).join() === 'Use a coding agent,Manual setup' && (await tabs.first().getAttribute('aria-selected')) === 'true', 'the coding agent is not the first choice')
    say(await page.locator('blockquote').isVisible() && !await page.locator('.steps').isVisible(), 'the prompt does not show first')
    await shot('install-agent', page.locator('.install'))
    await page.getByRole('button', { name: 'Copy prompt' }).click()
    await page.locator('#panel-agent [data-on]', { hasText: 'Copied' }).waitFor()
    say((await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)) <= 0, 'too wide after everything was pressed')

    await page.getByRole('tab', { name: 'Manual setup' }).click()
    await clear('manual setup')
    await taps('manual setup')
    const under = await page.locator('.command').evaluateAll((all) => all.filter((one) => one.checkVisibility() && one.querySelector('pre').getBoundingClientRect().bottom > one.querySelector('button').getBoundingClientRect().top + 0.5).length)
    say(!under, 'a Copy button lies on the code')
    await shot('install-manual', page.locator('.install'))
    const setup = await page.locator('.steps pre code').allTextContents()
    say((await page.locator('a[href="/install"]').count()) === 3, 'missing HTML installation links')
    await page.getByRole('link', { name: 'Find your user ID' }).click()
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
  const until = (test, what) => page.waitForFunction(test, null, { timeout: 40_000 }).catch(() => check(false, `${where}: ${what}`))
  await until(() => document.querySelector('[data-scene="hero"]').hasAttribute('data-playing'), 'the hero never starts')
  for (const [name, first, last] of [['share', 'before', 'in'], ['tv', 'store', 'code']]) {
    const scene = page.locator(`[data-scene="${name}"]`)
    check((await scene.getAttribute('data-step')) === first, `${where}: ${name} does not start at the beginning`)
    await scene.scrollIntoViewIfNeeded()
    await scene.evaluate((element) => element.scrollIntoView({ block: 'center', behavior: 'instant' }))
    if (view !== 'desktop' && name === 'share') await until(() => document.querySelector('[data-scene="share"]').dataset.side === 'kemi', 'share never shows the other screen')
    await page.waitForFunction(([id, step]) => document.querySelector(`[data-scene="${id}"]`).dataset.step === step, [name, last], { timeout: 40_000 })
      .catch(() => check(false, `${where}: ${name} never gets to the end`))
  }
  if (view !== 'desktop') {
    await until(() => document.querySelector('[data-scene="share"]').dataset.side === 'you', 'share does not come back to the first screen')
    const wide = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)
    check(wide <= 0, `${where}: ${wide} px too wide`)
  }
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
console.log(`Passed in ${ENGINES.map(([name]) => name).join(' and ')}, on a desk and three phones, dark and light.\n${readdirSync(shots).length} pictures are in site/out/screenshots`)
