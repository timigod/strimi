/** One person going through the whole app at one size in one engine. */
import { BURNED_IN, countPixels, SIGN, TOAST } from './pixels.mjs'

const PAGES = [['home', '/app', 'Home'], ['browse', '/app/browse', 'Browse'], ['library', '/app/library', 'Library'],
  ['connect', '/app/connect', 'Connect'], ['you', '/app/you', 'You']]

export async function walk(run) {
  const { page, origin, check, problems, outside } = run
  await seed(run)
  await page.goto(`${origin}/app`)
  await page.locator('.rail').first().waitFor()
  await page.evaluate(() => {
    window.kept = { video: document.querySelector('video'), canvas: document.querySelector('canvas') }
  })
  await shell(run)
  await liveRows(run)
  await toastOverDialog(run)
  await player(run)
  await comingBack(run)
  await bothThemes(run)
  check('nothing was requested from anywhere else', outside.length === 0, outside)
  check('no errors in the console', problems.length === 0, problems)
}

/** Two titles part way through, saved the way the player saves them. */
async function seed(run) {
  const { titles } = (await run.api('GET', '/api/titles')).body
  run.titles = titles
  run.progress = async (index, positionMs, api = run.api) => {
    const { id, title } = titles[index]
    const lease = (await api('POST', '/api/watch/leases', { itemId: id, maxBitrate: 4_000_000 })).body
    const { leaseId, generation } = lease
    const saved = await api('POST', '/api/watch/progress', { leaseId, generation, title, positionMs, durationMs: 24_000 })
    if (saved.status !== 204) throw new Error(`Progress answered ${saved.status}`)
    await api('POST', '/api/watch/stop', { leaseId, generation })
  }
  await run.progress(1, 9_000)
  await run.progress(2, 23_900)
}

/** Everything on screen that can be tapped and is too low to hit, or too narrow. */
export const tooLow = (page, inside) => page.evaluate(async (selector) => {
  const parts = [...document.querySelectorAll(selector)]
  // One that still slides in has a height that is off by a rounding error.
  await Promise.allSettled(parts.flatMap((part) => part.getAnimations()).map((moving) => moving.finished))
  return parts.flatMap((part) => [...part.querySelectorAll('a, button, input, select, textarea, [role=button]')])
    .filter((element) => element.checkVisibility({ visibilityProperty: true }))
    .map((element) => ({ element, box: element.getBoundingClientRect() }))
    .filter(({ element, box }) => box.height < 44 || (box.width < 44 && element.matches('a, button')))
    .map(({ element, box }) => `${element.getAttribute('aria-label') || element.name || element.textContent}: ${box.width} x ${box.height}`)
}, inside)

/** Every button on screen that says nothing to somebody who cannot see it. */
const unnamed = (page) => page.evaluate(() => [...document.querySelectorAll('.app-shell :is(a, button)')]
  .filter((element) => element.checkVisibility({ visibilityProperty: true }) && !element.ariaLabel && !element.textContent.trim())
  .map((element) => element.outerHTML.slice(0, 120)))

export const openPage = async ({ page }, name) => {
  await page.locator('nav[aria-label="Main"]:visible a', { hasText: name }).click()
  await page.waitForFunction((label) => document.querySelector('[aria-current="page"]')?.textContent.trim() === label, name)
}

export const openSettings = async (run) => {
  await openPage(run, 'You')
  await run.page.getByRole('button', { name: 'Settings' }).click()
}

const layout = () => {
  const root = document.documentElement
  const scroller = document.querySelector('.app-scroll')
  const wide = [...document.querySelectorAll('body *')].filter((element) => {
    if (element.closest('.rail > *, .theatre[data-open="false"], .visually-hidden, .toasts:not(:popover-open), dialog:not([open])')) return false
    if (element.closest('.picture, .poster')) return false
    const box = element.getBoundingClientRect()
    return box.width > 0 && (box.right > innerWidth + 0.5 || box.left < -0.5)
  })
  const fixed = [...document.querySelectorAll('body *')].filter((element) =>
    getComputedStyle(element).position === 'fixed' && !element.matches('dialog, [popover]'))
  return {
    overflow: Math.max(root.scrollWidth - innerWidth, scroller.scrollWidth - scroller.clientWidth),
    wide: wide.slice(0, 5).map((element) => element.outerHTML.slice(0, 90)),
    fixed: fixed.map((element) => element.outerHTML.slice(0, 90)),
    small: [...document.querySelectorAll('input:not([type=radio],[type=range])')].filter((input) => parseFloat(getComputedStyle(input).fontSize) < 16).length,
  }
}

export async function noOverflow({ page, check }, name) {
  const found = await page.evaluate(layout)
  check(`${name} does not overflow sideways`, found.overflow <= 0 && found.wide.length === 0, found)
  check(`${name} has nothing with a fixed position`, found.fixed.length === 0, found.fixed)
  check(`${name} has no input small enough to zoom`, found.small === 0, found.small)
}

const tabBarGap = (page) => page.evaluate(() => {
  const bar = document.querySelector('.app-tabbar').getBoundingClientRect()
  return { gap: innerHeight - bar.bottom, height: bar.height }
})

/** The page runs under the glass to the edge of the screen, and nothing on it ends up stuck there. */
async function bottomEdge({ page, check }, name) {
  const found = await page.evaluate(() => {
    const scroller = document.querySelector('.app-scroll')
    const bar = document.querySelector('.app-tabbar')
    const top = bar.getBoundingClientRect().top
    const low = (element) => element.getBoundingClientRect().bottom
    const parts = [...scroller.querySelectorAll('a, button, input, p, h2, img')]
      .filter((element) => element.checkVisibility({ visibilityProperty: true }) && !element.closest('dialog, .visually-hidden'))
    scroller.scrollTop = 0
    const hidden = parts.find((element) => element.matches('a, button') && low(element) > top)
    hidden?.scrollIntoView({ block: 'nearest' })
    const focused = hidden ? low(hidden) - top : 0
    scroller.scrollTop = scroller.scrollHeight
    return {
      page: innerHeight - low(scroller), bar: innerHeight - low(bar), focused, last: Math.max(...parts.map(low)) - top,
      words: innerHeight - Math.max(...[...bar.querySelectorAll('span')].map(low)),
      inset: parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--safe-bottom')) || 0,
    }
  })
  check(`${name}: the page and the tab bar both reach the bottom of the screen`, found.page === 0 && found.bar === 0, found)
  check(`${name}: nothing stays behind the tab bar`, found.focused <= 0.5 && found.last <= 0, found)
  check(`${name}: the words of the tabs are clear of the line iOS draws`, found.inset === 0 || found.words >= 16, found)
}

/** Opens the page of a title that is on screen, and plays it from there. */
export async function openTitle(page, title) {
  await page.locator('.title-card', { hasText: title }).first().click()
  await page.locator('.title-page h1', { hasText: title }).waitFor()
}
export async function playTitle(page, title) {
  await openTitle(page, title)
  await page.locator('.title-do .main').click()
}

async function shell(run) {
  const { page, check, size, engine, viewport, origin } = run
  for (const [name, route, label] of PAGES) {
    await openPage(run, label)
    check(`${name} has its own address`, new URL(page.url()).pathname === route, page.url())
    await noOverflow(run, name)
    const low = await tooLow(page, '.app-shell')
    check(`${name}: everything that can be tapped is at least 44 px high`, low.length === 0, low)
    const silent = await unnamed(page)
    check(`${name}: every button and link has a name`, silent.length === 0, silent)
  }
  await openPage(run, 'Home')
  const rail = await page.evaluate(() => document.querySelector('.rail > *').getBoundingClientRect().left)
  check('a rail starts at the 20 px gutter', rail >= 20, rail)
  if (size === 'desktop') {
    check('the tab bar gives way to links along the top', await page.locator('.app-tabbar').isHidden())
    return
  }

  const gaps = [await tabBarGap(page)]
  const watchGaps = page.evaluate(() => new Promise((done) => {
    const worst = []
    const until = performance.now() + 900
    const look = () => {
      worst.push(Math.abs(innerHeight - document.querySelector('.app-tabbar').getBoundingClientRect().bottom))
      if (performance.now() < until) requestAnimationFrame(look)
      else done(Math.max(...worst))
    }
    look()
  }))
  if (engine === 'chromium') {
    // Real touches, sent through the browser's own input pipeline.
    const devtools = await page.context().newCDPSession(page)
    const touch = (type, y) => devtools.send('Input.dispatchTouchEvent', {
      type, touchPoints: y === undefined ? [] : [{ x: viewport.width / 2, y }],
    })
    const drag = async (from, to) => {
      await touch('touchStart', from)
      for (let step = 1; step <= 20; step += 1) await touch('touchMove', from + ((to - from) * step) / 20)
      await touch('touchEnd')
    }
    await drag(viewport.height * 0.6, viewport.height * 0.2)
    await page.waitForTimeout(60)
    const moved = await page.evaluate(() => document.querySelector('.app-scroll').scrollTop)
    check('a touch drag scrolls the middle', moved > 0, moved)
    await drag(viewport.height * 0.3, viewport.height * 0.9)
  } else {
    // This WebKit takes no synthetic drag, so the scroller is moved by script.
    await page.evaluate(async () => {
      for (const top of [80, 300, 9_999, -200, 0]) {
        document.querySelector('.app-scroll').scrollTo({ top, behavior: 'smooth' })
        await new Promise((done) => setTimeout(done, 120))
      }
    })
  }
  check('the tab bar never leaves the bottom while scrolling', (await watchGaps) === 0, await watchGaps)
  check('the page itself never scrolls', await page.evaluate(() => scrollY === 0 && document.documentElement.scrollTop === 0))

  await openPage(run, 'Browse')
  await page.locator('input[type=search]').focus()
  const keyboard = Math.round(viewport.height * 0.4)
  const resize = (height) => page.evaluate((value) => {
    if (value === undefined) delete visualViewport.height
    else Object.defineProperty(visualViewport, 'height', { configurable: true, get: () => value })
    visualViewport.dispatchEvent(new Event('resize'))
  }, height)
  await resize(viewport.height - keyboard)
  const open = await page.evaluate(() => ({
    state: document.querySelector('.app-shell').dataset.keyboard,
    shell: document.querySelector('.app-shell').getBoundingClientRect().bottom,
    bar: document.querySelector('.app-tabbar').getBoundingClientRect().height,
    input: document.querySelector('input[type=search]').getBoundingClientRect().bottom,
  }))
  check('a keyboard folds the tab bar and the shell fits above it', open.state === 'open' && open.bar === 0
    && open.shell === viewport.height - keyboard && open.input < open.shell, open)
  await run.shot('dark-browse-keyboard')
  await resize(undefined)
  await openPage(run, 'You')
  await page.getByRole('button', { name: 'Connect', exact: true }).click()
  await page.getByLabel('Letterboxd username').focus()
  const keyboardTop = viewport.height - keyboard
  await resize(keyboardTop)
  await run.shot('dark-dialog-keyboard')
  const modalKeyboard = await page.evaluate(() => {
    const input = document.querySelector('dialog[open] input[name="username"]').getBoundingClientRect()
    const submit = document.querySelector('dialog[open] button[type="submit"]').getBoundingClientRect()
    return { inputBottom: input.bottom, submitBottom: submit.bottom, focused: document.activeElement?.name === 'username' }
  })
  check('a modal form stays above the keyboard', modalKeyboard.focused && modalKeyboard.inputBottom < keyboardTop && modalKeyboard.submitBottom < keyboardTop, modalKeyboard)
  await page.keyboard.press('Escape')
  await resize(undefined)
  await page.waitForFunction(() => !document.querySelector('dialog[open]') && document.querySelector('.app-shell').dataset.keyboard === 'closed')
  gaps.push(await tabBarGap(page))
  check('the tab bar sits exactly on the bottom, before and after a keyboard', gaps.every(({ gap, height }) => gap === 0 && height >= 54), gaps)
  check('the address is still the app', page.url().startsWith(origin))
}

async function liveRows(run) {
  const { page, check } = run
  await openPage(run, 'Library')
  await page.getByRole('button', { name: 'History' }).click()
  const key = run.titles[1].id
  const button = page.locator(`.row[data-key="${key}"] button`)
  await button.focus()
  await page.evaluate((id) => {
    const row = document.querySelector(`.row[data-key="${id}"]`)
    window.row = { row, button: row.querySelector('button'), text: row.querySelector('[data-part=position]').textContent, blurs: 0 }
    window.row.button.addEventListener('blur', () => (window.row.blurs += 1))
  }, key)
  // Another device moves this title on, and starts a new one that sorts above it.
  await run.progress(1, 14_000)
  await run.progress(4, 7_000)
  await page.waitForFunction(() => document.querySelectorAll('.row').length === 3 && window.row.row.querySelector('[data-part=position]').textContent !== window.row.text)
  const after = await page.evaluate(() => ({
    focused: document.activeElement === window.row.button, blurs: window.row.blurs, attached: window.row.button.isConnected,
    text: window.row.row.querySelector('[data-part=position]').textContent,
  }))
  check('a live update keeps the focused button focused', after.focused && after.blurs === 0 && after.attached, after)
  check('and still shows the new position', after.text.startsWith('0:10 left'), after.text)
}

async function toastOverDialog(run) {
  const { page, check } = run
  await openPage(run, 'Connect')
  await page.getByRole('button', { name: 'Show me how' }).click()
  await page.locator('dialog[open]').waitFor()
  await noOverflow(run, 'the dialog')
  await page.getByRole('button', { name: 'Copy address' }).click()
  const toast = page.locator('.toast')
  await toast.waitFor()
  await page.waitForTimeout(400)
  const box = await toast.boundingBox()
  // Under the backdrop its pale background would be dimmed to a third.
  const bright = countPixels(await page.screenshot({ clip: box }), TOAST, 6)
  check('a toast shows above an open dialog', bright > box.width * box.height * 0.5, { bright, box })
  await run.shot('dark-dialog-toast')
  await page.getByRole('button', { name: 'Done' }).click()
}

export async function videoIs(page, test) {
  // A direct watch link can finish navigation before the player has mounted.
  await page.locator('video').waitFor({ state: 'attached' })
  return page.waitForFunction(test)
}
export const time = (page) => page.evaluate(() => document.querySelector('video').currentTime)

async function player(run) {
  const { page, check, size, media, viewport, engine, measured, round } = run
  await openPage(run, 'Home')
  // Watched to its end before, so this starts from the beginning.
  await openTitle(page, 'The Long Orchard')
  const pressed = performance.now()
  await page.locator('.title-do .main').click()
  await videoIs(page, () => document.querySelector('video').currentTime > 0.1)
  measured[`${engine}-${size}`] = { firstPictureMs: round(performance.now() - pressed, 0) }
  check('the page underneath cannot be reached', await page.evaluate(() => document.querySelector('.app-shell').inert))
  check('the title is shown', (await page.locator('.chrome-top h1').textContent()) === 'The Long Orchard')
  await noOverflow(run, 'the player')

  const wake = () => page.locator('.surface').dispatchEvent('pointermove', { pointerType: 'mouse', pointerId: 99 })
  const choose = (name) => page.getByRole('radio', { name, exact: true }).first().check()
  const openPanel = async (name) => {
    await wake()
    if (!(await page.locator('.panel').isVisible())) await page.getByRole('button', { name }).click()
  }
  const closePanel = async () => {
    await page.keyboard.press('Escape')
    await page.locator('.panel').waitFor({ state: 'detached' })
  }
  const picture = () => page.evaluate(() => {
    const box = document.querySelector('.over-picture').getBoundingClientRect()
    return { x: box.x, y: box.y, width: box.width, height: box.height }
  })
  const hideChrome = () => page.waitForFunction(() => document.querySelector('.chrome').dataset.shown === 'false')

  const skip = page.getByRole('button', { name: 'Skip intro' })
  await skip.waitFor()
  await run.shot('dark-player-skip')
  await skip.click()
  await page.waitForFunction(() => !document.querySelector('video').seeking)
  const landed = await time(page)
  check('Skip intro lands on its end', landed >= 8.9 && landed < 11, landed)
  // Paused, so a slow machine is still at the same words when it gets to them.
  await page.evaluate(() => {
    const video = document.querySelector('video')
    video.pause()
    video.currentTime = 9.5
  })

  await page.waitForFunction(() => {
    const video = document.querySelector('video')
    return !video.seeking && video.readyState >= 2 && Math.abs(video.currentTime - 9.5) < 0.1
  })
  // Text subtitles, drawn by the app.
  await openPanel('Subtitles and sound')
  await choose('English')
  const words = page.locator('.over-picture p').first()
  await words.waitFor()
  const low = await tooLow(page, '.theatre')
  check('the player: everything that can be tapped is at least 44 px high', low.length === 0, low)
  check('captions show the line for this moment', (await words.textContent()) === 'Too quiet, if you ask me.', await words.textContent())
  const style = () => words.evaluate((element) => {
    const { fontSize, color } = getComputedStyle(element)
    return { size: parseFloat(fontSize), color }
  })
  const sizes = {}
  for (const name of ['S', 'M', 'L', 'XL']) {
    await choose(name)
    sizes[name] = (await style()).size
  }
  check('S, M, L and XL are four rising sizes', sizes.S < sizes.M && sizes.M < sizes.L && sizes.L < sizes.XL, sizes)
  check('captions are warm white', (await style()).color === 'rgb(232, 230, 223)', await style())
  const covered = await page.evaluate(() => {
    const panel = document.querySelector('.panel').getBoundingClientRect()
    const line = document.querySelector('.over-picture p').getBoundingClientRect()
    return Math.max(0, Math.min(panel.right, line.right) - Math.max(panel.left, line.left)) > 0
      && Math.min(panel.bottom, line.bottom) - Math.max(panel.top, line.top) > 0
  })
  if (size !== 'desktop') check('held upright, the panel leaves the captions in view', !covered)
  await page.waitForTimeout(260)
  const gap = await page.evaluate(() => document.querySelector('.scrub').getBoundingClientRect().top
    - document.querySelector('.over-picture').lastElementChild.getBoundingClientRect().bottom)
  check('even the largest captions stay clear of the controls', gap >= 0, gap)
  await choose('M')
  await run.shot('dark-player-subtitle-panel')
  await page.waitForFunction(() => document.querySelector('track').track.cues?.length === 3)
  const hidden = () => page.evaluate(() => ({ mode: document.querySelector('track').track.mode, lines: document.querySelectorAll('.over-picture p').length }))
  check('the same captions wait in the native track', (await hidden()).mode === 'hidden')
  const phoneFullScreen = (name) => page.evaluate((event) => document.querySelector('video').dispatchEvent(new Event(event)), name)
  await phoneFullScreen('webkitbeginfullscreen')
  const inside = await hidden()
  await phoneFullScreen('webkitendfullscreen')
  const outside = await hidden()
  check('they swap to the native track and back in one step', inside.mode === 'showing' && inside.lines === 0
    && outside.mode === 'hidden' && outside.lines === 1, { inside, outside })

  // Styled subtitles, with a font that came inside the video.
  const fontsBefore = media.requests.filter((request) => request.raw.includes('/Attachments/')).length
  const drawnAfter = await page.evaluate(() => new Promise((done) => {
    const canvas = document.querySelector('canvas')
    // Timestamp the draw, excluding the cost of reading the whole canvas back.
    const option = [...document.querySelectorAll('.panel label')].find((label) => label.textContent === 'English, Styled')
    const started = performance.now()
    const observer = new MutationObserver(() => {
      if (!canvas.width || canvas.hidden) return
      const elapsed = performance.now() - started
      const ink = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data
      if (!ink.some((value, index) => index % 4 === 3 && value > 0)) return
      observer.disconnect()
      clearTimeout(timeout)
      done(elapsed)
    })
    observer.observe(canvas, { attributes: true, attributeFilter: ['hidden', 'width', 'height'] })
    const timeout = setTimeout(() => { observer.disconnect(); done(Infinity) }, 5_000)
    option.querySelector('input').click()
  }))
  measured[`${engine}-${size}`].styledWhilePausedMs = round(drawnAfter, 0)
  check('styled subtitles show at once in a paused film', drawnAfter < 500 && await page.evaluate(() => document.querySelector('video').paused), drawnAfter)
  await page.waitForFunction(() => [...document.fonts].some((face) => face.family.includes('Strimi Sign') && face.status === 'loaded'))
  check('the font came through a signed address', media.requests.filter((request) => request.raw.includes('/Attachments/6')).length > fontsBefore)
  const widths = await page.evaluate(() => ['"Strimi Sign", Arial', 'Arial'].map((font) => {
    const ink = document.createElement('canvas').getContext('2d')
    ink.font = `700 100px ${font}`
    return ink.measureText('HARBOUR SIGN').width
  }))
  check('and the browser draws with it', widths[0] !== widths[1], widths)
  await page.evaluate(() => document.querySelector('video').play())
  await closePanel()
  await hideChrome()
  const area = (await picture()).width * (await picture()).height
  await waitForPixels(page, picture, SIGN, area * 0.005)
  const signs = countPixels(await page.screenshot({ clip: await picture() }), SIGN, 70)
  check('the sign is drawn at the top of the picture', signs > area * 0.005, { signs, area })
  await run.shot('dark-player-styled')

  // Gestures, on the bare picture.
  const middle = { x: viewport.width / 2, y: viewport.height * 0.3 }
  // Timed inside the page, so a busy machine cannot blur the threshold.
  await page.evaluate(() => {
    window.hold = {}
    document.querySelector('.surface').addEventListener('pointerdown', () => (window.hold.down = performance.now()), { once: true, capture: true })
    const { set, get } = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'playbackRate')
    Object.defineProperty(document.querySelector('video'), 'playbackRate', { configurable: true, get, set(rate) {
      if (rate === 2) window.hold.after = performance.now() - window.hold.down
      set.call(this, rate)
    } })
  })
  await page.mouse.move(middle.x, middle.y)
  await page.mouse.down()
  await page.waitForFunction(() => document.querySelector('video').playbackRate === 2)
  await page.mouse.up()
  const hold = await page.evaluate(() => {
    const video = document.querySelector('video')
    const released = video.playbackRate
    delete video.playbackRate
    return { after: window.hold.after, released }
  })
  check('holding for 380 ms doubles the speed until release', hold.after >= 380 && hold.after < 600 && hold.released === 1, hold)
  const seekTo = (seconds) => page.evaluate((to) => {
    document.querySelector('video').currentTime = to
  }, seconds)
  await page.evaluate(() => {
    window.taps = []
    document.querySelector('.surface').addEventListener('pointerup', () => window.taps.push(performance.now()), { capture: true })
  })
  /** Two taps, sent again if a busy machine let them land too far apart to be a pair. */
  const doubleTap = async (x) => {
    for (let tries = 0; tries < 5; tries += 1) {
      await page.waitForTimeout(320)
      const before = await time(page)
      await page.mouse.click(x, middle.y)
      await page.mouse.click(x, middle.y)
      const gap = await page.evaluate(() => window.taps.at(-1) - window.taps.at(-2))
      await page.waitForFunction(() => !document.querySelector('video').seeking)
      if (gap < 250) return (await time(page)) - before
    }
    throw new Error('Two taps never landed close enough together')
  }
  // Stop the clock between samples. A late animation frame should not be measured as a seek.
  await page.evaluate(() => document.querySelector('video').pause())
  await seekTo(3)
  await page.waitForFunction(() => !document.querySelector('video').seeking && Math.abs(document.querySelector('video').currentTime - 3) < 0.1)
  const forward = await doubleTap(viewport.width - 60)
  // A seek lands on a frame, and the fixtures have 24 of them in a second.
  const frame = 1 / 24
  check('two taps on the right go ten seconds on', forward >= 10 - frame && forward < 11.5, forward)
  const back = await doubleTap(60)
  check('two taps on the left go ten seconds back', back <= -8.5 && back >= -10 - frame, back)

  await page.evaluate(() => document.querySelector('video').play())

  // Scrub preview, taken from the title's own sheet of pictures.
  await wake()
  await page.locator('.scrub input').dispatchEvent('pointermove', {
    pointerType: 'mouse', clientX: viewport.width / 2, clientY: viewport.height - 80,
  })
  await page.locator('.scrub-preview').waitFor()
  const preview = await page.evaluate(() => getComputedStyle(document.querySelector('.scrub-preview > div')).backgroundPosition)
  check('the scrub preview shows the picture for that moment', /^(-160px -90px|-320px -90px)$/.test(preview), preview)
  await run.shot('dark-player-scrub')
  await page.locator('.scrub input').dispatchEvent('pointerleave', { pointerType: 'mouse' })

  // Picture subtitles, which need a new stream with them drawn in.
  await seekTo(5)
  const leaseBefore = media.stops.length
  await openPanel('Subtitles and sound')
  await choose('English, Picture')
  await closePanel()
  await waitForPixels(page, picture, BURNED_IN, area * 0.005)
  const burned = countPixels(await page.screenshot({ clip: await picture() }), BURNED_IN, 70)
  check('picture subtitles are drawn into the stream', burned > area * 0.005, { burned, area })
  const after = await time(page)
  check('and the film carries on from the same place', after >= 4.5 && after < 12, after)
  check('the canvas is put away', await page.locator('canvas').isHidden())
  await hideChrome()
  await run.shot('dark-player-burned-in')
  await waitUntil(() => media.stops.length > leaseBefore)
  check('the stream before it was stopped', media.stops.length > leaseBefore)

  await openPanel('Quality')
  if (size === 'phone') {
    await page.setViewportSize({ width: 393, height: 852 })
    await page.evaluate(() => {
      document.documentElement.style.setProperty('--safe-top', '59px')
      document.documentElement.style.setProperty('--safe-bottom', '34px')
    })
    const layout = await page.evaluate(() => {
      const video = document.querySelector('video').getBoundingClientRect()
      const panel = document.querySelector('.panel').getBoundingClientRect()
      return { video: video.height, gap: panel.top - video.bottom, bottom: panel.bottom }
    })
    check('a short panel leaves room for the full picture on a phone', layout.video >= 393 * 9 / 16 && Math.abs(layout.gap) < 1 && layout.bottom <= 752, layout)
    await run.shot('dark-player-safe-area')
    await page.evaluate(() => {
      document.documentElement.style.removeProperty('--safe-top')
      document.documentElement.style.removeProperty('--safe-bottom')
    })
    await page.setViewportSize(viewport)
  }
  await run.shot('dark-player-quality')
  const names = await page.locator('.panel label').allTextContents()
  check('quality is three plain choices', /^Auto, now (high|medium|low)$/.test(names[0]) && names.slice(1).join() === 'Best,Save data', names)
  await choose('Save data')
  const small = () => media.requests.some((request) => request.raw.includes('/master.m3u8') && request.raw.includes(run.titles[2].id)
    && request.url.searchParams.get('VideoBitrate') === '1308000')
  await waitUntil(small)
  check('saving data asks for a small stream', small())
  await videoIs(page, () => document.querySelector('video').videoWidth > 0 && !document.querySelector('.spinner'))
  await closePanel()
}

async function waitForPixels(page, picture, colour, enough) {
  await waitUntil(async () => countPixels(await page.screenshot({ clip: await picture() }), colour, 70) > enough)
}

async function waitUntil(test, limitMs = 8_000) {
  const until = performance.now() + limitMs
  while (performance.now() < until) {
    if (await test()) return
    await new Promise((done) => setTimeout(done, 80))
  }
}

async function comingBack(run) {
  const { page, check, media, origin } = run
  // The elements remembered when the app first opened, against the ones here now.
  const same = () => page.evaluate(() => Object.is(window.kept.video, document.querySelector('video'))
    && Object.is(window.kept.canvas, document.querySelector('canvas')) && window.kept.video.isConnected
    && window.kept.canvas.isConnected && document.querySelectorAll('video, canvas').length === 2)
  await page.keyboard.press('Escape')
  await page.waitForFunction(() => !document.querySelector('.app-shell').inert)
  await openPage(run, 'Browse')
  const scrollDown = () => page.evaluate(async () => {
    const scroller = document.querySelector('.app-scroll')
    scroller.scrollTop = 120
    await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)))
    return scroller.scrollTop
  })
  const card = page.locator('.title-card', { hasText: 'Northbound, Slowly' })
  await card.waitFor()
  const shelf = await scrollDown()
  await card.evaluate((element) => element.click())
  const watch = page.locator('.title-do .main')
  await watch.waitFor()
  const scrolled = await scrollDown()
  for (const round of [1, 2]) {
    await watch.evaluate((element) => {
      element.focus({ preventScroll: true })
      element.click()
    })
    await videoIs(page, () => document.querySelector('video').currentTime > 0.1)
    const during = await page.evaluate(() => document.querySelector('.app-scroll').scrollTop)
    const back = await page.evaluate(() => new Promise((done) => {
      const started = performance.now()
      new MutationObserver(() => done({
        ms: performance.now() - started, top: document.querySelector('.app-scroll').scrollTop,
      })).observe(document.querySelector('.app-shell'), { attributeFilter: ['inert'] })
      document.querySelector('.theatre [aria-label="Back"]').click()
    }))
    check(`visit ${round}: the page underneath never moved`, during === scrolled && back.top === scrolled, { scrolled, during, back })
    check(`visit ${round}: it is still the same video and canvas`, await same())
    check(`visit ${round}: focus is back on Watch`, await page.evaluate(() => document.activeElement?.matches('.title-do .main')))
  }

  await page.locator('.app-topbar [aria-label="Back"]').click()
  await card.waitFor()
  const returned = await page.waitForFunction((top) => document.querySelector('.app-scroll').scrollTop === top, shelf).then(() => true, () => false)
  check('Back from a title is where the list was left', returned, await page.evaluate(() => document.querySelector('.app-scroll').scrollTop))
  check('and on the title that was open', await page.evaluate(() => document.activeElement?.textContent.includes('Northbound')))

  // Closing the page mid-film must stop the encoding too.
  await playTitle(page, 'Northbound, Slowly')
  await videoIs(page, () => document.querySelector('video').currentTime > 0.1)
  const play = media.playsOf(run.viewer).at(-1)
  await page.goto('about:blank')
  const wasStopped = () => media.stops.some((stop) => stop.playSessionId === play)
  await waitUntil(wasStopped)
  check('closing the page stops its encoding', wasStopped(), play)
  check('no stop was ever sent without a name', media.stops.every((stop) => stop.deviceId && stop.playSessionId))
  await page.goto(`${origin}/app`)
  await page.locator('.rail').first().waitFor()
}

/** A picture of every page, top and bottom, for somebody to look at. */
async function bothThemes(run) {
  const { page, check, size } = run
  // A phone is shown as it is from the Home Screen, where iOS draws a line over the bottom.
  if (size === 'phone') await page.evaluate(() => document.documentElement.style.setProperty('--safe-bottom', '34px'))
  for (const theme of ['Dark', 'Light']) {
    await openSettings(run)
    await page.getByRole('radio', { name: theme, exact: true }).check({ force: true })
    await page.waitForFunction((name) => document.documentElement.dataset.theme === name, theme.toLowerCase())
    for (const [name, , label] of PAGES) {
      await openPage(run, label)
      await page.waitForTimeout(120)
      await run.shot(`${theme.toLowerCase()}-${name}`)
      const more = await page.evaluate(() => {
        const scroller = document.querySelector('.app-scroll')
        scroller.scrollTop = scroller.scrollHeight
        return scroller.scrollTop > 40
      })
      if (more) await run.shot(`${theme.toLowerCase()}-${name}-bottom`)
      if (size !== 'desktop') await bottomEdge(run, `${theme.toLowerCase()} ${name}`)
      await page.evaluate(() => (document.querySelector('.app-scroll').scrollTop = 0))
    }
    if (theme === 'Light') {
      await openPage(run, 'Browse')
      await openTitle(page, 'Harbour Lights')
      await run.shot('light-title')
    }
  }
  await page.waitForTimeout(500)
  await page.reload()
  await page.waitForFunction(() => document.documentElement.dataset.theme === 'light')
  check('the theme is remembered', true)
  await openSettings(run)
  await page.getByRole('button', { name: 'Sign out here' }).click()
  await page.getByRole('heading', { name: 'Sign in' }).waitFor()
  await noOverflow(run, 'sign in')
  await run.shot('light-sign-in')
}
