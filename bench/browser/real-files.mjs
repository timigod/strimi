/** Files as release groups make them, and the player inside another program's pages. */
import { RELEASE } from '../lib/media-server.mjs'
import { choose, panel, press, until } from './one-thing.mjs'
import { time, tooLow, videoIs } from './walk.mjs'

const LONG = 'A name for a track that is much too long to fit on a single row of this list'

/** How far the chosen row is inside the list, once the page has settled. */
const rowInList = (page) => page.evaluate(async () => {
  await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)))
  const [inner, row] = [document.querySelector('.options.short'), document.querySelector('.options.short label:has(:checked)')].map((one) => one.getBoundingClientRect())
  return { above: row.top - inner.top, below: inner.bottom - row.bottom, top: document.querySelector('.panel').scrollTop }
})

/**
 * Stops the film at a moment, and waits until its picture is there. It has to be
 * playing first: the player itself seeks to where the sound and picture begin,
 * and WebKit for Linux can hang for good when it is paused during that seek.
 */
async function stopAt(page, seconds) {
  await videoIs(page, () => {
    const { currentTime, paused, seeking, readyState } = document.querySelector('video')
    return !paused && !seeking && readyState >= 3 && currentTime > 0.5
  })
  await page.evaluate((to) => {
    const video = document.querySelector('video')
    video.pause()
    video.currentTime = to
  }, seconds)
  await page.waitForFunction((to) => {
    const { currentTime, seeking, readyState } = document.querySelector('video')
    return !seeking && readyState >= 2 && Math.abs(currentTime - to) < 0.5
  }, seconds)
}

/** Thirty languages, a marked dub, and styled subtitles that can be made plain. */
export async function manyTracks(run) {
  const { page, origin, check, media, viewer, shot } = run
  await page.goto(`${origin}/app/watch/${RELEASE.Id}`)
  await videoIs(page, () => document.querySelector('video').currentTime > 0.1)
  const play = media.playsOf(viewer).at(-1)
  const master = media.requests.find((request) => request.raw.includes('/master.m3u8') && request.url.searchParams.get('PlaySessionId') === play)
  check('English is played, not the marked dub', master.url.searchParams.get('AudioStreamIndex') === '3', master.raw)

  await panel(page, 'Subtitles and sound')
  const names = await page.locator('.panel .options label').allTextContents()
  check('English comes first, then the rest by name', names.slice(0, 5).join('; ') === 'Off; English; English, Styled; Arabic; Chinese', names)
  check('sound has short names', names.slice(-3).join('; ') === 'Turkish, 5.1; English, Commentary; English, 5.1', names)
  check('no name of a release group is shown', names.every((name) => !/GRP|SUBRIP|Dolby/.test(name)), names)
  check('subtitles start out off', await page.getByRole('radio', { name: 'Off', exact: true }).isChecked())

  /** The groups that are cut off or out of sight before anything is scrolled. */
  const outOfView = (groups) => page.evaluate((wanted) => {
    const sheet = document.querySelector('.panel').getBoundingClientRect()
    const parts = [...document.querySelectorAll('.panel legend, .panel .field > span')]
    return wanted.filter((name) => {
      const box = parts.find((one) => one.textContent === name)?.parentElement.getBoundingClientRect()
      return !box || box.top < sheet.top || box.top + 44 > sheet.bottom
    })
  }, groups)
  const list = await page.evaluate(() => {
    const { clientHeight, scrollHeight } = document.querySelector('.options.short')
    return { clientHeight, scrollHeight }
  })
  check('the long list scrolls inside a few rows', list.clientHeight <= 200 && list.scrollHeight > 1_200, list)
  await choose(page, 'English')
  const STYLE = ['Size', 'Weight', 'Behind the words', 'Height']
  await page.getByText('Behind the words').waitFor()
  const hidden = await outOfView(['Subtitles', ...STYLE, 'Sound'])
  check('style and sound are in view under it', hidden.length === 0, hidden)
  await shot('dark-player-many-subtitles')

  // The dot of a chosen row keeps clear of its words, also where those wrap.
  const dot = await page.evaluate((words) => {
    const span = document.querySelector('.options.short input:checked + span')
    const before = span.firstChild.data
    span.firstChild.data = words
    const text = document.createRange()
    text.selectNodeContents(span)
    const mark = getComputedStyle(span, '::after')
    const inner = span.getBoundingClientRect().right - parseFloat(getComputedStyle(span).paddingRight)
    const seen = { width: mark.width, rows: text.getClientRects().length, gap: inner - parseFloat(mark.width) - text.getBoundingClientRect().right }
    span.firstChild.data = before
    return seen
  }, LONG)
  check('the dot is whole and clear of a name that wraps', dot.width === '8px' && dot.rows > 1 && dot.gap >= 9.9, dot)

  // A film that stands still at a moment when something is said.
  await stopAt(page, 9.5)
  const words = page.locator('.over-picture p')
  const drawn = async () => ({ canvas: await page.locator('canvas').isVisible(), words: await words.count() })
  const isStyled = async () => {
    const { canvas, words: lines } = await drawn()
    return canvas && lines === 0
  }
  const isPlain = async () => {
    const { canvas, words: lines } = await drawn()
    return !canvas && lines > 0
  }
  await choose(page, 'English, Styled')
  check('a styled track starts out styled', await until(isStyled) && await page.getByRole('radio', { name: 'Styled', exact: true }).isChecked(), await drawn())
  check('with no style of our own to pick', (await outOfView(STYLE)).length === STYLE.length)
  await choose(page, 'Plain')
  check('Plain shows the same words as captions', await until(isPlain), await drawn())
  const fontSize = () => words.first().evaluate((element) => parseFloat(getComputedStyle(element).fontSize))
  await choose(page, 'S')
  const small = await fontSize()
  await choose(page, 'XL')
  check('and size works on them at once', await fontSize() > small, { small, large: await fontSize() })
  await choose(page, 'M')
  const under = await outOfView(['Subtitles', 'Look', ...STYLE, 'Sound'])
  check('everything is still in view with that choice', under.length === 0, under)
  const low = await tooLow(page, '.panel')
  check('every choice is at least 44 px high', low.length === 0, low)
  await shot('dark-player-plain-subtitles')
  const kept = await rowInList(page)
  check('and so is the chosen row', kept.above >= 0 && kept.below >= 0, kept)
  await choose(page, 'Styled')
  check('Styled brings the drawing back', await until(isStyled), await drawn())

  for (const name of ['Plain', 'Styled', 'Plain']) await choose(page, name)
  await until(isPlain)
  await page.waitForTimeout(500)
  check('quick changes leave only the last one', await isPlain(), await drawn())

  // Another stream of the same film keeps the choice. Another track does not.
  const plays = media.playsOf(viewer).length
  await page.keyboard.press('Escape')
  await panel(page, 'Quality')
  await choose(page, 'Save data')
  await until(() => media.playsOf(viewer).length > plays)
  await videoIs(page, () => !document.querySelector('.spinner') && document.querySelector('video').readyState >= 2)
  check('a change of quality keeps it plain', await until(isPlain), { ...await drawn(), at: await time(page) })
  await page.keyboard.press('Escape')
  await panel(page, 'Subtitles and sound')
  await choose(page, 'Off')
  await choose(page, 'English, Styled')
  check('picked again, it is styled again', await until(isStyled), await drawn())

  await choose(page, 'Vietnamese')
  await page.keyboard.press('Escape')
  await panel(page, 'Subtitles and sound')
  const chosen = await rowInList(page)
  check('the list opens at the chosen row', chosen.above >= 0 && chosen.below >= 0 && chosen.top === 0, chosen)
}

/** Holds the film still at a moment with words, and opens the list of tracks. */
async function heldStill({ page, origin }) {
  await page.goto(`${origin}/app/watch/${RELEASE.Id}`)
  await stopAt(page, 9.5)
  await panel(page, 'Subtitles and sound')
}

/** Where things are on the page, once it has settled. */
const boxes = (page, names) => page.evaluate(async (selectors) => {
  await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)))
  return Object.fromEntries(Object.entries(selectors).map(([name, selector]) => {
    const { left, top, right, bottom, width, height } = document.querySelector(selector).getBoundingClientRect()
    return [name, { left, top, right, bottom, width, height }]
  }))
}, names)
const apart = (a, b) => a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top

/**
 * How far down the page the first drawn row of the styled subtitles is. Read from
 * the drawing itself, because the shade behind the title changes its colours.
 */
const topOfDrawing = (page) => page.evaluate(() => {
  const canvas = document.querySelector('canvas')
  if (canvas.hidden || canvas.width === 0) return undefined
  const { data } = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height)
  const at = data.findIndex((value, index) => index % 4 === 3 && value > 0)
  const box = canvas.getBoundingClientRect()
  return at < 0 ? undefined : box.top + Math.floor(at / 4 / canvas.width) * box.height / canvas.height
})

/** A sign at the top of the picture, with a panel open on a phone held upright. */
export async function signUnderTheTitle(run) {
  const { page, check, shot } = run
  await heldStill(run)
  await choose(page, 'English, Styled')
  await until(() => page.locator('canvas').isVisible())
  await until(async () => await topOfDrawing(page) !== undefined)
  const seen = await boxes(page, { title: '.chrome-top h1', bar: '.chrome-top', video: 'video', canvas: 'canvas', stage: '.over-picture', panel: '.panel' })
  const sign = await topOfDrawing(page)
  check('the title and the panel are both on screen', seen.title.width > 0 && seen.panel.height > 0, seen)
  check('the drawing starts below the title', apart(seen.canvas, seen.title) && seen.canvas.top >= seen.bar.bottom, seen)
  check('so does the sign in it', sign !== undefined && sign >= seen.bar.bottom && sign < seen.canvas.bottom, { sign, ...seen })
  check('the drawing ends above the panel', seen.canvas.bottom <= seen.panel.top, seen)
  const { canvas, video, stage } = seen
  const middle = (one) => [(one.left + one.right) / 2, (one.top + one.bottom) / 2]
  const off = middle(canvas).map((at, axis) => Math.abs(at - middle(video)[axis]))
  check('the drawing lies on the picture', Math.max(...off) <= 1 && canvas.height <= video.height + 1 && Math.abs(canvas.width / canvas.height - 16 / 9) < 0.02, { off, ...seen })
  check('and plain words would keep to the same picture', Math.abs(stage.left - canvas.left) < 1 && Math.abs(stage.bottom - canvas.bottom) < 1 && Math.abs(stage.width - canvas.width) < 1, seen)
  await shot('dark-player-sign-under-title')

  await page.keyboard.press('Escape')
  await page.locator('.panel').waitFor({ state: 'detached' })
  await videoIs(page, () => document.querySelector('video').clientHeight === innerHeight)
  const after = await boxes(page, { canvas: 'canvas', video: 'video' })
  check('without the panel both are back in the middle', after.video.top === 0 && Math.abs(middle(after.canvas)[1] - middle(after.video)[1]) <= 1, after)
}

/** The largest plain words, with a panel open over the right of a wide picture. */
export async function wordsBesideThePanel(run) {
  const { page, check, shot } = run
  for (const [size, viewport] of [['desktop', { width: 1280, height: 800 }], ['sideways phone', { width: 844, height: 390 }]]) {
    await page.setViewportSize(viewport)
    await heldStill(run)
    await choose(page, 'English, Styled')
    await choose(page, 'Plain')
    await page.locator('.over-picture p').first().waitFor()
    const wide = await boxes(page, { stage: '.over-picture' })
    await choose(page, 'XL')
    const seen = await boxes(page, { words: '.over-picture p', stage: '.over-picture', panel: '.panel', video: 'video' })
    const lines = await page.evaluate(() => {
      const text = document.createRange()
      text.selectNodeContents(document.querySelector('.over-picture'))
      return [...text.getClientRects()].map(({ left, right, top, bottom }) => ({ left, right, top, bottom }))
    })
    check(`${size}: no word is under the panel`, lines.length > 0 && lines.every((line) => apart(line, seen.panel)), { lines, ...seen })
    check(`${size}: every word is on screen`, lines.every((line) => line.left >= 0 && line.top >= 0 && line.bottom <= viewport.height), { lines, ...seen })
    check(`${size}: the words have room beside it`, seen.stage.width >= viewport.width / 3 && seen.stage.width === wide.stage.width, seen)
    if (size === 'desktop') await shot('dark-player-largest-beside-panel')
    await page.keyboard.press('Escape')
    await page.locator('.panel').waitFor({ state: 'detached' })
    const after = await boxes(page, { stage: '.over-picture' })
    check(`${size}: without the panel they have the whole picture`, after.stage.width > seen.stage.width, { after, seen })
    await panel(page, 'Subtitles and sound')
    await choose(page, 'M')
  }
}

/** Somebody another program sent here a month ago, whose session has run out. */
export async function sessionRanOut(run) {
  const { page, context, origin, check, shot } = run
  await context.clearCookies()
  const notice = page.locator('.notice')
  const button = (name) => notice.getByRole('button', { name, exact: true })
  const link = notice.getByRole('link', { name: 'Switch to classic player' })
  const start = async (query) => {
    await page.goto(`${origin}/app/watch/${RELEASE.Id}${query}`)
    await notice.getByText('Sign in to watch this.').waitFor()
  }
  const back = encodeURIComponent('/app/library?from=shelf')
  const fallback = encodeURIComponent('/watch/42?t=90')

  await start(`?back=${back}&fallback=${fallback}`)
  check('there is a way back and another player', await button('Go back').isVisible() && await link.isVisible())
  check('and no way to a code they do not have', await button('Sign in').count() === 0 && await page.locator('input').count() === 0)
  await page.emulateMedia({ colorScheme: 'light' })
  await page.evaluate(() => window.strimiTheme.use('light'))
  const colors = await button('Go back').evaluate((el) => {
    const s = getComputedStyle(el)
    return { fg: s.color, bg: s.backgroundColor }
  })
  check('Go back keeps dark-surface contrast in light theme', colors.fg === 'rgb(243, 240, 234)' && colors.bg === 'rgb(38, 35, 42)', colors)
  await page.emulateMedia({ colorScheme: 'dark' })
  await page.evaluate(() => window.strimiTheme.use('dark'))
  const low = await tooLow(page, '.notice')
  check('each is at least 44 px high', low.length === 0, low)
  await shot('dark-player-session-ran-out')
  await button('Go back').click()
  await page.waitForURL(`${origin}/app/library?from=shelf`)
  check('Go back leads to where they came from', true)

  await start(`?back=${back}&fallback=${fallback}`)
  await link.click()
  await page.waitForURL(`${origin}/watch/42?t=90`)
  check('and the other player opens', true)

  await start(`?fallback=${fallback}`)
  check('without a way back only the other player is offered', await link.isVisible() && await notice.getByRole('button').count() === 0)
  await start(`?back=${back}`)
  check('without another player only the way back is offered', await button('Go back').isVisible() && await notice.getByRole('button').count() === 1 && await link.count() === 0)
  for (const query of ['', `?back=${encodeURIComponent('//evil.com')}&fallback=${encodeURIComponent('/watch/..;/app')}`]) {
    await start(query)
    check(`${query || 'nothing'} offers no way out`, await button('Go back').count() === 0 && await link.count() === 0 && await button('Sign in').isVisible())
  }
  await button('Sign in').click()
  await page.getByRole('heading', { name: 'Sign in' }).waitFor()
  check('Sign in still leads to the code', new URL(page.url()).pathname === '/app', page.url())
}

/** Where Back and the other player lead when another program opened this one. */
export async function waysOut(run) {
  const { page, origin, check, shot } = run
  const link = page.getByRole('link', { name: 'Switch to classic player' })
  const start = async (query, playable = true) => {
    await page.goto(`${origin}/app/watch/${RELEASE.Id}${query}`)
    await page.getByRole('button', { name: 'Quality', exact: true }).waitFor({ state: 'attached' })
    // Exercise each exit on a working stream. Navigating during the initial
    // fetch can cancel a segment as WebKit tears the document down.
    if (playable) await videoIs(page, () => {
      const { buffered } = document.querySelector('video')
      return buffered.length > 0 && buffered.end(buffered.length - 1) > 23.5
    })
    await page.evaluate(() => (window.samePage = true))
  }
  const at = () => page.evaluate(() => ({ path: location.pathname + location.search, samePage: window.samePage === true }))

  await start(`?back=${encodeURIComponent('/app/library?from=shelf')}`)
  // Let the destination load before the next watch link tears it down.
  const library = ['/api/library/items', '/api/requests/activity'].map((path) =>
    page.waitForResponse((response) => response.url() === origin + path && response.ok()))
  await press(page, 'Back')
  await page.waitForURL(`${origin}/app/library?from=shelf`)
  await Promise.all(library.map(async (response) => (await response).finished()))
  await page.locator('.grid .title-card').first().waitFor()
  check('Back goes to the page that was asked for, as a new page', !(await at()).samePage, await at())

  for (const bad of ['javascript:alert(1)', '//evil.com', 'https://evil.com', '/\\evil.com', '/app/../healthz', '/healthz', '/application', '/app/..;/healthz', '/app/..%2fhealthz']) {
    const named = encodeURIComponent(bad)
    await start(`?back=${named}&fallback=${named}`)
    await panel(page, 'Quality')
    check(`${bad} is no other player`, await link.count() === 0)
    await page.keyboard.press('Escape')
    await press(page, 'Back')
    await until(async () => (await at()).path === '/app')
    const after = await at()
    check(`${bad} is no way back`, after.path === '/app' && after.samePage, after)
  }

  await start('')
  await panel(page, 'Quality')
  check('by itself there is no other player to go to', await link.count() === 0)

  await start(`?fallback=${encodeURIComponent('/watch/42?t=90')}`)
  await panel(page, 'Quality')
  const { height } = await link.boundingBox()
  check('the other player is offered under Quality', await link.getAttribute('href') === '/watch/42?t=90' && height >= 44, height)
  await shot('dark-player-other-player')
  await link.click()
  await page.waitForURL(`${origin}/watch/42?t=90`)
  check('and the link goes there', true)

  await page.route('**/api/watch/leases', (route) => route.fulfill({ status: 502, contentType: 'application/json', body: '{}' }))
  await start('?fallback=/watch/42', false)
  await page.locator('.notice').waitFor()
  check('it is offered when a film does not play', await page.locator('.notice').getByRole('link').getAttribute('href') === '/watch/42')
  await shot('dark-player-failed-other-player')
  await start('', false)
  await page.locator('.notice').waitFor()
  check('and by itself that offers nothing more', await page.locator('.notice').getByRole('link').count() === 0)
}
