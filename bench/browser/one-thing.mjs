/** Shorter runs. Each looks at one thing that people do. */
import { UNLISTED } from '../lib/media-server.mjs'
import { openPage, openSettings, playTitle, time, tooLow, videoIs } from './walk.mjs'

const FILM = 'Harbour Lights'

async function open(run, title = FILM) {
  const { page, origin } = run
  if (!page.url().startsWith(`${origin}/app`)) await page.goto(`${origin}/app`)
  await openPage(run, 'Browse')
  await playTitle(page, title)
  await videoIs(page, () => document.querySelector('video').currentTime > 0.1 && !document.querySelector('.spinner'))
}

export const wake = (page) => page.locator('.surface').dispatchEvent('pointermove', { pointerType: 'mouse', pointerId: 99 })
/** Shows the controls and presses one. On a busy machine they can fade before the press, so it is tried again. */
export const press = async (page, name) => {
  for (let tries = 1; ; tries += 1) {
    await wake(page)
    try {
      return await page.locator('.theatre').getByRole('button', { name, exact: true }).click({ timeout: 2_000 })
    } catch (error) {
      if (tries === 5) throw error
    }
  }
}
const back = async (page) => {
  await press(page, 'Back')
  await page.waitForFunction(() => !document.querySelector('.app-shell').inert)
}
/** Opens a panel. Its list goes to the chosen row at once, so a press waits for that. */
export const panel = async (page, name) => {
  await press(page, name)
  await page.locator('.panel').waitFor()
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))))
}
/** The picture goes back to the middle once a panel has closed. */
const settled = async (page) => {
  await page.locator('.panel').waitFor({ state: 'detached' })
  await videoIs(page, () => document.querySelector('video').clientHeight === innerHeight)
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))))
}
export const choose = (page, name) => page.getByRole('radio', { name, exact: true }).first().check({ force: true })
export const until = async (test, limitMs = 6_000) => {
  const end = performance.now() + limitMs
  while (performance.now() < end) {
    if (await test()) return true
    await new Promise((done) => setTimeout(done, 50))
  }
  return false
}
const box = (page, selector) => page.evaluate((one) => {
  const { x, y, width, height, right, bottom } = document.querySelector(one).getBoundingClientRect()
  return { x, y, width, height, right, bottom }
}, selector)

/** Taps, drags and keys on the bar that shows where the film is. */
export async function timeline(run) {
  const { page, check, engine, shot } = run
  await open(run)
  await wake(page)
  const bar = await box(page, '.scrub input')
  const y = bar.y + bar.height / 2
  for (const share of [0.6, 0.2]) {
    await wake(page)
    await page.touchscreen.tap(bar.x + bar.width * share, y)
    await page.waitForFunction(() => !document.querySelector('video').seeking)
    const at = await time(page)
    check(`a tap at ${share * 100}% goes there`, Math.abs(at - 24 * share) < 1.5, at)
    check(`and the preview is gone after it (${share * 100}%)`, await page.locator('.scrub-preview').count() === 0)
  }
  const tracked = () => page.evaluate(() => {
    const [video, input] = [document.querySelector('video'), document.querySelector('.scrub input')]
    return { at: video.currentTime, thumb: input.valueAsNumber / 1000 }
  })
  const first = await tracked()
  await page.waitForFunction((from) => document.querySelector('video').currentTime > from + 1.5, first.at)
  const later = await tracked()
  check('the thumb goes on following the film', later.thumb > first.thumb && Math.abs(later.thumb - later.at) < 1.1, { first, later })

  if (engine === 'chromium') {
    const devtools = await page.context().newCDPSession(page)
    const touch = (type, share) => devtools.send('Input.dispatchTouchEvent', { type, touchPoints: share === undefined ? [] : [{ x: bar.x + bar.width * share, y }] })
    await wake(page)
    await touch('touchStart', 0.3)
    for (const share of [0.35, 0.4, 0.45, 0.5]) await touch('touchMove', share)
    check('a drag shows the picture for that moment', await page.locator('.scrub-preview').isVisible())
    const during = await time(page)
    await shot('dark-player-scrub-drag')
    await touch('touchEnd')
    await page.waitForFunction(() => !document.querySelector('video').seeking)
    const after = await time(page)
    check('and goes there only when it ends', Math.abs(after - 12) < 1.5 && Math.abs(during - 12) > 1.5, { during, after })
    await wake(page)
    await touch('touchStart', 0.8)
    await touch('touchCancel')
    const cancelled = await time(page)
    check('a drag the phone takes over changes nothing', Math.abs(cancelled - after) < 4 && await page.locator('.scrub-preview').count() === 0, { after, cancelled })
  }

  await page.evaluate(() => document.querySelector('video').pause())
  await page.locator('.scrub input').focus()
  const from = await time(page)
  for (const key of ['ArrowRight', 'ArrowRight', 'ArrowRight']) await page.keyboard.press(key)
  await until(async () => (await time(page)) > from + 1)
  const right = await time(page)
  for (const key of ['ArrowLeft', 'ArrowLeft']) await page.keyboard.press(key)
  await until(async () => (await time(page)) < right - 0.5)
  const left = await time(page)
  check('arrow keys move it both ways', right - from > 1.4 && right - from < 3.6 && right - left > 1.4 && right - left < 2.6, { from, right, left })
  check('with no preview left behind', await page.locator('.scrub-preview').count() === 0)

  // Each seek starts following the film again. Only one follower may be left.
  await page.evaluate(async () => {
    const video = document.querySelector('video')
    await video.play()
    for (const to of [3, 9, 5, 12, 4, 8]) {
      video.currentTime = to
      await new Promise((done) => video.addEventListener('seeked', done, { once: true }))
    }
  })
  const loops = await page.evaluate(() => new Promise((done) => {
    const ask = window.requestAnimationFrame
    let asked = 0
    let frames = 0
    window.requestAnimationFrame = (run) => {
      asked += 1
      return ask.call(window, run)
    }
    const count = () => {
      frames += 1
      if (frames < 30) return void ask.call(window, count)
      window.requestAnimationFrame = ask
      done(asked / frames)
    }
    ask.call(window, count)
  }))
  check('one loop follows the film, however often it is moved', loops > 0.5 && loops < 1.2, loops)
}

/**
 * A mouse that points at the bar, drags to somewhere else and then stays still.
 * The film is paused, so nothing but the drag can move it.
 */
export async function mouseDrags(run) {
  const { page, check } = run
  await open(run)
  await page.evaluate(() => document.querySelector('video').pause())
  await wake(page)
  const bar = await box(page, '.scrub input')
  const y = bar.y + bar.height / 2
  const previews = () => page.evaluate(() => [...document.querySelectorAll('.scrub-preview')].map((one) => one.textContent))
  for (const [from, to, shown] of [[0.15, 0.65, '0:15'], [0.76, 0.3, '0:07']]) {
    const name = `a drag from ${from * 100}% to ${to * 100}%`
    await page.mouse.move(bar.x + bar.width * from, y)
    await page.locator('.scrub-preview').waitFor()
    await page.mouse.down()
    await page.mouse.move(bar.x + bar.width * to, y, { steps: 12 })
    const during = await previews()
    await page.mouse.up()
    check(`${name} shows where it is`, during.length === 1 && during[0] === shown, during)
    await page.waitForTimeout(350)
    const soon = await previews()
    const at = await until(async () => Math.abs((await time(page)) - 24 * to) <= 0.3, 3_000)
    check(`${name} goes there`, at, await time(page))
    await page.waitForTimeout(1_250)
    const later = await previews()
    check(`${name} leaves no preview behind`, soon.length === 0 && later.length === 0, { soon, later })
    check(`${name} stays there`, Math.abs((await time(page)) - 24 * to) <= 0.3, await time(page))
  }
  await page.mouse.move(bar.x + bar.width * 0.5, y)
  await page.locator('.scrub-preview').waitFor()
  check('pointing at the bar again shows a preview again', /^0:1[12]$/.test((await previews())[0]), await previews())
}

/** Where captions sit on a phone, and whether everything about them can be found. */
export async function subtitlesOnAPhone(run) {
  const { page, check, api, shot } = run
  const style = (subtitles) => api('PUT', '/api/preferences', { theme: 'dark', subtitles })
  await style({ size: 'M', weight: 'regular', backdrop: 'shadow', lift: 30 })
  await open(run)
  await panel(page, 'Subtitles and sound')
  await choose(page, 'English')
  await page.locator('.over-picture p').waitFor()
  const seen = await page.evaluate(() => {
    const sheet = document.querySelector('.panel').getBoundingClientRect()
    const names = ['Subtitles', 'Size', 'Weight', 'Behind the words', 'Height', 'Sound']
    const parts = [...document.querySelectorAll('.panel legend, .panel .field > span')]
    return {
      hidden: names.filter((name) => {
        const part = parts.find((one) => one.textContent === name)?.getBoundingClientRect()
        return !part || part.top < sheet.top || part.bottom > sheet.bottom
      }),
      height: sheet.height, bottom: innerHeight - sheet.bottom, more: document.querySelector('.panel').scrollHeight - document.querySelector('.panel').clientHeight,
    }
  })
  check('every group of choices is in view without scrolling', seen.hidden.length === 0 && seen.bottom >= 0, seen)
  const low = await tooLow(page, '.panel')
  check('every choice is at least 44 px high', low.length === 0, low)
  await shot('dark-player-subtitle-sheet')
  const words = await box(page, '.over-picture p')
  const sheet = await box(page, '.panel')
  check('the words stay in view while they are changed', words.bottom <= sheet.y, { words, sheet })
  const end = await page.evaluate(() => {
    const element = document.querySelector('.panel')
    element.scrollTop = element.scrollHeight
    const last = [...element.querySelectorAll('.options label')].at(-1).getBoundingClientRect()
    return element.getBoundingClientRect().bottom - last.bottom
  })
  check('the last choice is whole at the end of the list', end >= 12, end)
  await page.keyboard.press('Escape')
  await page.evaluate(() => document.querySelector('video').pause())
  await settled(page)
  const place = await page.evaluate(() => {
    const picture = document.querySelector('.over-picture')
    const word = picture.lastElementChild.getBoundingClientRect()
    const button = document.querySelector('.chrome-middle .big').getBoundingClientRect()
    const video = document.querySelector('video')
    const height = video.clientWidth * video.videoHeight / video.videoWidth
    return {
      height, lift: getComputedStyle(picture).getPropertyValue('--subtitle-lift-px').trim(),
      gap: (video.clientHeight + height) / 2 - word.bottom, overButton: button.bottom - word.top,
    }
  })
  check('30% is 30% of the height of the picture', place.height === 219.375 && place.lift === '65.81px' && Math.abs(place.gap - 65.81) < 0.6, place)
  check('and the words are clear of the button in the middle', place.overButton <= 0, place)
  await shot('dark-player-raised-subtitles')
  await style({ size: 'XL', weight: 'bold', backdrop: 'pill', lift: 30 })
  await page.reload()
  await videoIs(page, () => document.querySelector('video').currentTime > 0.6)
  await panel(page, 'Subtitles and sound')
  await choose(page, 'English')
  await page.keyboard.press('Escape')
  await page.evaluate(() => {
    const video = document.querySelector('video')
    video.pause()
    video.currentTime = 2
  })
  await page.locator('.over-picture p').first().waitFor()
  await settled(page)
  const large = await page.evaluate(() => {
    const words = [...document.querySelectorAll('.over-picture p')].map((word) => word.getBoundingClientRect())
    return { top: words[0].top, button: document.querySelector('.chrome-middle .big').getBoundingClientRect().bottom }
  })
  check('the largest words are clear of it too', large.top >= large.button, large)

  await back(page)
  await openSettings(run)
  const preview = async () => page.evaluate(() => {
    const frame = document.querySelector('.subtitle-preview').getBoundingClientRect()
    const word = document.querySelector('.subtitle-preview p').getBoundingClientRect()
    return { above: word.top - frame.top, below: frame.bottom - word.bottom, left: word.left - frame.left, right: frame.right - word.right }
  })
  await page.locator('.subtitle-preview p').waitFor()
  const inside = await preview()
  check('the preview on You holds the largest words, raised all the way', Object.values(inside).every((space) => space >= 0), inside)
  await page.locator('.subtitle-preview').scrollIntoViewIfNeeded()
  await shot('dark-you-preview-largest')
}

/** Changes of mind on a slow line, then leaving before any answer is in. */
export async function quickChoices(run) {
  const { page, check, api, server, person } = run
  await page.route('**/api/watch/leases', async (route) => {
    const response = await route.fetch()
    await new Promise((done) => setTimeout(done, 450))
    await route.fulfill({ response }).catch(() => undefined)
  })
  await open(run)
  // The place is kept from five seconds into the film.
  await videoIs(page, () => document.querySelector('video').currentTime > 5.2)
  const changes = async (...names) => {
    await panel(page, 'Quality')
    for (const name of names) {
      await choose(page, name)
      await page.waitForTimeout(60)
    }
    await page.keyboard.press('Escape')
  }
  const nothingLeft = async (name) => {
    const none = await until(() => server.openLeases(person) === 0)
    await page.waitForTimeout(700)
    const rows = (await api('GET', '/api/activity')).body.rows
    check(`${name}: no stream stays open after leaving`, none && server.openLeases(person) === 0, server.openLeases(person))
    check(`${name}: and nothing says it is playing`, rows.length > 0 && rows.every((row) => !row.playing), rows)
    check(`${name}: the place in the film is kept`, rows[0].positionMs > 4_000, rows[0])
  }
  await changes('Best', 'Save data')
  await back(page)
  await nothingLeft('two choices, Back')

  await open(run)
  await changes('Best', 'Save data', 'Best', 'Save data')
  await page.waitForTimeout(1_500)
  await videoIs(page, () => !document.querySelector('.spinner') && document.querySelector('video').readyState >= 3)
  check('after four choices there is one stream', server.openLeases(person) === 1, server.openLeases(person))
  await back(page)
  await nothingLeft('four choices, Back')

  // A place in the film that is slow to arrive must not find its stream replaced.
  const refused = []
  const note = (response) => response.status() === 409 && refused.push(new URL(response.url()).pathname)
  await page.route('**/api/watch/progress', async (route) => {
    await new Promise((done) => setTimeout(done, 400))
    await route.continue().catch(() => undefined)
  })
  page.on('response', note)
  await open(run)
  await changes('Best')
  await page.waitForTimeout(1_500)
  await back(page)
  await nothingLeft('a slow save, Back')
  check('a slow save is never refused', refused.length === 0, refused)
  page.off('response', note)
  await page.unroute('**/api/watch/progress')

  // Ended from elsewhere just before a choice, which must not open it again.
  let lease
  const learn = async (response) => {
    if (response.url().endsWith('/api/watch/leases') && response.ok()) lease = await response.json()
  }
  page.on('response', learn)
  await open(run)
  page.off('response', learn)
  // With all of it here, no refused segment can tell the player before the choice does.
  await videoIs(page, () => {
    const { buffered } = document.querySelector('video')
    return buffered.length > 0 && buffered.end(buffered.length - 1) > 23.5
  })
  await panel(page, 'Quality')
  const ended = await fetch(`${run.origin}/api/watch/leases/${lease.leaseId}/revoke`, { method: 'POST', headers: { Cookie: await run.signIn() } })
  await choose(page, 'Save data')
  await page.locator('.notice p', { hasText: 'This was stopped, or signed out somewhere else.' }).waitFor()
  check('a stream ended elsewhere is not opened again by a choice', ended.status === 204 && server.openLeases(person) === 0, server.openLeases(person))
  await page.getByRole('button', { name: 'Go back' }).click()
  await page.waitForFunction(() => !document.querySelector('.app-shell').inert)

  // Leaving before the very first answer.
  await page.locator('.title-do .main').click()
  await page.waitForTimeout(150)
  await page.evaluate(() => history.back())
  await nothingLeft('left while starting')
}

/** A browser that loses the picture once. The stream is built again, and has to be started again. */
export async function lostPicture(run) {
  const { page, origin, check } = run
  await page.goto(`${origin}/app`)
  await page.evaluate(() => {
    window.lost = 0
    const { appendBuffer } = SourceBuffer.prototype
    SourceBuffer.prototype.appendBuffer = function () {
      window.lost += 1
      SourceBuffer.prototype.appendBuffer = appendBuffer
      const video = document.querySelector('video')
      Object.defineProperty(video, 'error', { configurable: true, value: { code: 3, message: 'Lost' } })
      setTimeout(() => delete video.error, 0)
      throw new Error('Lost')
    }
  })
  await playTitle(page, FILM)
  await videoIs(page, () => document.querySelector('video').currentTime > 0.5 && !document.querySelector('video').paused)
  check('the film plays after the picture is lost once', await page.evaluate(() => window.lost) === 1)
}

/** A laptop that slept. Its stream ran out, and nobody ended it, so it simply carries on. */
export async function longSilence(run) {
  const { page, check, server, person } = run
  const leases = []
  page.on('response', async (response) => {
    if (response.url().endsWith('/api/watch/leases') && response.ok()) leases.push((await response.json()).leaseId)
  })
  await open(run)
  await videoIs(page, () => document.querySelector('video').currentTime > 5.2)
  const carriesOn = async (name, count, from) => {
    check(`${name}: a new stream is asked for`, await until(() => leases.length === count), leases)
    await page.waitForFunction((at) => {
      const video = document.querySelector('video')
      return video.currentTime > at && !video.paused && !document.querySelector('.spinner, .notice')
    }, from)
    check(`${name}: the film goes on from its place`, (await time(page)) < from + 8, await time(page))
    check(`${name}: with one stream open`, await until(() => server.openLeases(person) === 1), server.openLeases(person))
  }
  let at = await time(page)
  server.lapse(person)
  await carriesOn('while playing', 2, at)

  await page.evaluate(() => document.querySelector('video').pause())
  at = await time(page)
  server.lapse(person)
  await page.waitForTimeout(1_000)
  await press(page, 'Play')
  await carriesOn('after a pause', 3, at)
  await back(page)
}

/** The edges of a phone, where the hand that holds it rests. */
export async function edges(run) {
  const { page, check, viewport } = run
  await open(run)
  await wake(page)
  const buttons = await page.evaluate(() => [...document.querySelectorAll('.theatre button, .theatre input')]
    .filter((one) => one.checkVisibility({ visibilityProperty: true }))
    .map((one) => ({ name: one.ariaLabel ?? one.textContent, ...one.getBoundingClientRect().toJSON() })))
  const tooFarOut = buttons.filter((one) => one.left <= 20 || one.right >= viewport.width - 20)
  check('nothing to press is within 20 px of either side', buttons.length >= 7 && tooFarOut.length === 0, tooFarOut)
  const bar = buttons.find((one) => one.name === 'Position')
  check('the timeline is as tall as a finger needs', bar.height >= 44, bar)
  const heights = [...new Set(buttons.map((one) => Math.round(one.top + one.height / 2)))]
  const state = () => page.evaluate(() => {
    const video = document.querySelector('video')
    return { path: location.pathname, paused: video.paused, panel: document.querySelector('.panel') !== null, full: document.fullscreenElement !== null }
  })
  const before = await state()
  for (const y of heights) {
    for (const x of [15, viewport.width - 15]) {
      // Apart from each other, because two quick taps are a skip.
      await page.waitForTimeout(350)
      await wake(page)
      const [place, clock] = [await time(page), performance.now()]
      await page.touchscreen.tap(x, y)
      await page.waitForTimeout(100)
      const after = await state()
      const moved = (await time(page)) - place
      const passed = (performance.now() - clock) / 1000
      const same = JSON.stringify(after) === JSON.stringify(before) && moved >= -0.1 && moved <= passed + 0.5
      check(`a tap at ${x}, ${y} changes nothing about the film`, same, { before, after, moved, passed })
    }
  }
  await back(page)
}

/** What a finished film says about itself, and playing it again. */
export async function endOfFilm(run) {
  const { page, check, api, server, person } = run
  await open(run)
  const toTheEnd = async () => {
    await page.evaluate(() => (document.querySelector('video').currentTime = 23.2))
    await page.getByRole('button', { name: 'Play again' }).waitFor()
  }
  const row = async () => (await api('GET', '/api/activity')).body.rows[0]
  await toTheEnd()
  check('the end closes the stream', await until(() => server.openLeases(person) === 0))
  const ended = await row()
  check('and the film is watched, not playing', ended.positionMs === ended.durationMs && !ended.playing, ended)
  await run.shot('dark-player-ended')

  await page.getByRole('button', { name: 'Play again' }).click()
  await videoIs(page, () => document.querySelector('video').currentTime > 0.3 && document.querySelector('video').currentTime < 6 && !document.querySelector('video').paused)
  check('Play again starts over on a new stream', server.openLeases(person) === 1, server.openLeases(person))
  await toTheEnd()
  await until(() => server.openLeases(person) === 0)
  check('seeking straight to the end does not auto-log to the diary', (await api('GET', '/api/diary')).body.entries.length === 0)
  const bar = await box(page, '.scrub input')
  await page.mouse.click(bar.x + bar.width * 0.3, bar.y + bar.height / 2)
  await videoIs(page, () => document.querySelector('video').currentTime > 7 && !document.querySelector('video').paused)
  const at = await time(page)
  check('so does going back on the bar, from there', at < 13 && server.openLeases(person) === 1, at)
  await page.getByRole('button', { name: 'Play again' }).waitFor({ timeout: 25_000 })
  await back(page)
  await page.locator('.toast', { hasText: 'is in your diary' }).getByRole('button', { name: 'Rate it' }).click()
  const editor = page.locator('dialog[open]')
  await editor.waitFor()
  await run.shot('dark-finished')
  await editor.getByRole('slider', { name: 'Rating' }).focus()
  for (let step = 0; step < 8; step += 1) await page.keyboard.press('ArrowRight')
  await editor.getByRole('button', { name: 'Save', exact: true }).click()
  await until(async () => await editor.count() === 0)
  const { entries } = (await api('GET', '/api/diary')).body
  check('closing a finished film offers to rate it, and it is in the diary once', entries.length === 1 && entries[0].rating === 4, entries)
  await openPage(run, 'Library')
  await page.getByRole('button', { name: 'History' }).click()
  const text = page.locator('.row [data-part=position]').first()
  await until(async () => (await text.textContent()) === 'Watched')
  check('Library says Watched and nothing else', (await text.textContent()) === 'Watched', await text.textContent())
}

/** Into full screen and back out, where the browser has it and where it does not. */
export async function fullScreen(run) {
  const { page, check, problems, measured, engine } = run
  await open(run)
  await wake(page)
  const button = page.getByRole('button', { name: 'Full screen' })
  const supported = await page.evaluate(() => document.fullscreenEnabled === true)
  measured[`${engine}FullScreenTested`] = supported
  check('the button shows only where it can work', (await button.isVisible()) === supported, supported)
  if (supported) {
    await button.click()
    await page.waitForFunction(() => document.fullscreenElement !== null)
    await back(page)
    await page.waitForFunction(() => document.fullscreenElement === null)
    await page.mouse.move(5, 300)
    await page.locator('nav[aria-label="Main"]:visible a', { hasText: 'Library' }).click()
    check('leaving the player leaves full screen, and the page works', new URL(page.url()).pathname === '/app/library', page.url())

    // The same with the Back of the browser, which presses nothing in the player.
    await open(run)
    await press(page, 'Full screen')
    await page.waitForFunction(() => document.fullscreenElement !== null)
    await page.evaluate(() => history.back())
    await page.waitForFunction(() => document.fullscreenElement === null && !document.querySelector('.app-shell').inert)
    await page.locator('nav[aria-label="Main"]:visible a', { hasText: 'Home' }).click()
    check('so does the Back of the browser, at the first click', new URL(page.url()).pathname === '/app', page.url())
    await open(run)
  } else await back(page)

  // A browser with neither way in.
  await page.evaluate(() => {
    const no = { configurable: true, get: () => false }
    Object.defineProperty(document, 'fullscreenEnabled', no)
    Object.defineProperty(document.querySelector('video'), 'webkitSupportsFullscreen', no)
  })
  if (supported) await back(page)
  await open(run)
  await wake(page)
  check('no button where nothing can fill the screen', await button.count() === 0)
  await page.keyboard.press('f')
  await back(page)

  // An iPhone, which has only its own player, and refuses to open that too early.
  await page.evaluate(() => {
    const video = document.querySelector('video')
    window.phone = { asked: 0, left: 0 }
    Object.defineProperties(video, {
      webkitSupportsFullscreen: { configurable: true, get: () => true },
      webkitDisplayingFullscreen: { configurable: true, get: () => window.phone.inside === true },
      webkitEnterFullscreen: { configurable: true, value: () => {
        window.phone.asked += 1
        throw new DOMException('Not ready', 'InvalidStateError')
      } },
      webkitExitFullscreen: { configurable: true, value: () => (window.phone.left += 1) },
    })
  })
  await open(run)
  await wake(page)
  await button.click()
  await page.evaluate(() => (window.phone.inside = true))
  await back(page)
  const phone = await page.evaluate(() => window.phone)
  check('a phone is asked for its own player, and closes it on the way out', phone.asked === 1 && phone.left === 1, phone)
  const thrown = problems.filter((text) => /InvalidState|Fullscreen|Not ready/i.test(text))
  check('a refusal is not an error', thrown.length === 0, thrown)
}

/** The colours before anybody has signed in, and while a page is loading. */
export async function darkAndLight(run) {
  const { page, check, context, origin, shot } = run
  // Writes down every theme the page has from its very first moment.
  await context.addInitScript(() => {
    window.themes = []
    const look = () => {
      const { theme } = document.documentElement?.dataset ?? {}
      const colour = document.body ? getComputedStyle(document.body).backgroundColor : undefined
      const now = `${theme} ${colour}`
      if (document.body && window.themes.at(-1) !== now) window.themes.push(now)
      if (performance.now() < 1_500) requestAnimationFrame(look)
    }
    requestAnimationFrame(look)
  })
  const LIGHT = 'light rgb(246, 243, 238)'
  const DARK = 'dark rgb(0, 0, 0)'
  const themes = async () => {
    await page.waitForFunction(() => performance.now() > 1_500)
    return page.evaluate(() => window.themes)
  }
  const only = (list, theme) => list.length === 1 && list[0] === theme

  await page.goto(`${origin}/app/you?tab=settings`)
  await page.getByRole('radio', { name: 'Light', exact: true }).check({ force: true })
  await page.waitForTimeout(600)
  await page.reload()
  const light = await themes()
  check('a saved light theme never starts out dark', only(light, LIGHT), light)
  await page.getByRole('radio', { name: 'Dark', exact: true }).check({ force: true })
  await page.waitForTimeout(600)
  await page.emulateMedia({ colorScheme: 'light' })
  await page.reload()
  const dark = await themes()
  check('a saved dark theme stays dark on a light device', only(dark, DARK), dark)

  await context.clearCookies()
  await page.evaluate(() => localStorage.clear())
  await page.reload()
  await page.getByRole('heading', { name: 'Sign in' }).waitFor()
  const out = await themes()
  check('signed out, a light device gets the light theme', only(out, LIGHT), out)
  await shot('light-sign-in-by-device')
  await page.emulateMedia({ colorScheme: 'dark' })
  check('and follows the device when that changes', await until(() => page.evaluate(() => document.documentElement.dataset.theme === 'dark')))
  await page.reload()
  const night = await themes()
  check('signed out, a dark device gets the dark one', only(night, DARK), night)
}

/** Two apps, one place. What another app saved is where this one starts, and the other way round. */
export async function anotherApp({ page, origin, check, media, viewer, shot }) {
  const TICKS = 10_000_000
  const { Id: id } = UNLISTED
  const name = 'Harbour Patrol, S9\u00a0E14'
  const saved = () => media.placeOf(viewer, id)
  const { titles } = await page.context().request.get(`${origin}/api/titles`).then((answer) => answer.json())
  check('the list does not have this title', titles.length > 0 && titles.every((title) => title.id !== id))
  media.setPlace(viewer, id, { PlaybackPositionTicks: 9 * TICKS, LastPlayedDate: new Date().toISOString() })
  await page.goto(`${origin}/app/watch/${id}`)
  await videoIs(page, () => document.querySelector('video').currentTime > 9.1)
  const start = await time(page)
  check('it starts where the other app stopped', start < 12, start)
  await wake(page)
  check('and is called by its name', await page.locator('.theatre h1').textContent() === name, await page.locator('.theatre h1').textContent())
  await shot('dark-player-unlisted')

  await press(page, 'Pause')
  await videoIs(page, () => document.querySelector('video').paused)
  const paused = await time(page)
  const arrived = await until(() => Math.abs(saved().PlaybackPositionTicks / TICKS - paused) < 0.05)
  check('a pause is saved to the media server to the moment', arrived, { paused, saved: saved() })
  const mine = () => media.reports.filter((report) => report.ItemId === id && media.playsOf(viewer).includes(report.PlaySessionId))
  check('it was told about the start and the pause', mine()[0].step === 'Start' && await until(() => mine().some((report) => report.EventName === 'pause')), mine())

  // Closed without a pause, the page has only its last breath to say where it was.
  await wake(page)
  await page.locator('.theatre').getByRole('button', { name: 'Play', exact: true }).click()
  await videoIs(page, () => !document.querySelector('video').paused)
  await page.waitForTimeout(900)
  const left = await page.evaluate(() => {
    addEventListener('pagehide', () => sessionStorage.setItem('left', document.querySelector('video').currentTime))
    return sessionStorage.length
  })
  await page.goto(`${origin}/healthz`)
  const at = Number(await page.evaluate(() => sessionStorage.getItem('left')))
  check('closing the page saves the place it was closed at', await until(() => Math.abs(saved().PlaybackPositionTicks / TICKS - at) < 0.3), { left, at, saved: saved() })
  check('and says that it stopped', await until(() => mine().at(-1).step === 'Stopped'), mine().at(-1))

  // The other app goes back a little, later than all of that.
  media.setPlace(viewer, id, { PlaybackPositionTicks: 6 * TICKS, LastPlayedDate: new Date(Date.now() + 1000).toISOString() })
  await page.goto(`${origin}/app/watch/${id}`)
  await videoIs(page, () => document.querySelector('video').currentTime > 6.1)
  check('the place saved last is the one that counts', await time(page) < 9, await time(page))
  await page.evaluate(() => (document.querySelector('video').currentTime = 23.2))
  await page.getByRole('button', { name: 'Play again' }).waitFor()
  check('the end marks it as watched there', await until(() => saved().Played && saved().PlaybackPositionTicks === 0), saved())
}

/** A real media server starts an encoding over when its first segment is asked for again. */
export async function slowStart(run) {
  const { page, origin, check, media, viewer } = run
  media.settings.slowFor = viewer
  await page.goto(`${origin}/app`)
  await page.locator('.rail .title-card').first().click()
  await page.locator('.title-do .main').click()
  await page.waitForFunction(() => document.querySelector('video').currentTime > 0.2, undefined, { timeout: 40_000 })
  const plays = media.playsOf(viewer)
  const asked = media.requests.filter((request) => request.url.pathname.endsWith('/0.ts') && plays.includes(request.url.searchParams.get('PlaySessionId')))
  // Automatic quality may step down meanwhile, which is another encoding.
  check('an encoding that is slow to begin is asked for once', asked.length > 0 && asked.length === plays.length, { plays, asked: asked.map((one) => one.raw) })
}
