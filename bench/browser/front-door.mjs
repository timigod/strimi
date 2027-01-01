/** What people do before and after they watch: find, ask, set up a TV, look back, let friends in. */
import { startMediaServer } from '../lib/media-server.mjs'
import { HELD_ON_TO, REFUSED, startOtherServices } from '../lib/other-services.mjs'
import { client, freePort, startStrimi } from '../lib/strimi.mjs'
import { FILMS } from '../lib/world.mjs'
import { measureSignIn } from './viewer-reality.mjs'
import { choose, until } from './one-thing.mjs'
import { noOverflow, openPage, openSettings, openTitle, tooLow, videoIs } from './walk.mjs'

const button = (where, name) => where.getByRole('button', { name, exact: true })
const heading = (page, name) => page.getByRole('heading', { name, exact: true })
const dialog = (page) => page.locator('dialog[open]')
const said = (page, text) => page.locator('.toast', { hasText: text }).last().waitFor()

/** The same three things that hold for every page. */
async function sound(run, name) {
  await noOverflow(run, name)
  const low = await tooLow(run.page, '.app-shell, dialog[open]')
  run.check(`${name}: everything that can be tapped is at least 44 px high`, low.length === 0, low)
}

/** Leaves somebody in the middle of one episode of a show, with none finished. */
async function begin(api, show, number) {
  const { itemId, title } = (await api('GET', '/api/library/items')).body.items.find((item) => item.title === show)
  const { episodes } = (await api('GET', `/api/library/shows/${itemId}/seasons/1`)).body
  const episode = episodes.find((one) => one.episodeNumber === number)
  const { leaseId, generation } = (await api('POST', '/api/watch/leases', { itemId: episode.itemId, maxBitrate: 4_000_000 })).body
  await api('POST', '/api/watch/progress', { leaseId, generation, title, positionMs: 8_000, durationMs: 24_000 })
  await api('POST', '/api/watch/stop', { leaseId, generation })
}

/** What is new, and what somebody was in the middle of. */
export async function atHome(run) {
  const { page, origin, check, api, shot } = run
  const { titles } = (await api('GET', '/api/titles')).body
  for (const { id, title } of [titles[1], titles[4], titles[5]]) {
    const { leaseId, generation } = (await api('POST', '/api/watch/leases', { itemId: id, maxBitrate: 4_000_000 })).body
    await api('POST', '/api/watch/progress', { leaseId, generation, title, positionMs: 8_000, durationMs: 24_000 })
    await api('POST', '/api/watch/stop', { leaseId, generation })
  }
  await page.goto(`${origin}/app`)
  const recent = page.getByRole('region', { name: 'Recently added' })
  await recent.waitFor()
  check('Home opens straight into rows with no hero banner', await page.locator('.hero').count() === 0 && await recent.locator('.title-card').count() > 2)
  check('a friend is not told who added what', await page.getByText('Added by').count() === 0)
  const score = await page.locator('.title-card .score').first().textContent()
  check('posters have a score', Number(score) > 0, score)
  check('a show that is partly here can be started', await until(async () => await page.locator('.title-card', { hasText: 'Night Ferry' }).getByText('Ready · 3 eps').count() > 0))

  const rail = page.getByRole('region', { name: 'Continue watching' })
  const cards = rail.locator('.going')
  check('Continue watching has what was begun', await until(async () => await cards.count() === 3), await cards.count())
  // The first one, so that another title takes its place.
  const leaving = await cards.first().locator('.name').textContent()
  await button(rail, `Remove ${leaving} from Continue watching`).click()
  check('one of them goes with one tap', await until(async () => await cards.count() === 2), await cards.count())
  const words = page.locator('.toast span').last()
  await words.waitFor()
  check('and it is named as it goes', await words.textContent() === `${leaving} removed`, { leaving, said: await words.textContent() })
  await page.locator('.toast button', { hasText: 'Undo' }).last().click()
  check('and comes back with Undo', await until(async () => await cards.count() === 3), await cards.count())
  const onTop = await rail.locator('.glyph').first().evaluate((mark) => {
    const [scroller, bar] = ['.app-scroll', '.app-topbar'].map((name) => document.querySelector(name))
    const hadNoTop = bar.getBoundingClientRect().height < 1
    if (hadNoTop) document.documentElement.style.setProperty('--safe-top', '59px')
    const middle = (box) => box.top + box.height / 2
    scroller.scrollTop += middle(mark.getBoundingClientRect()) - middle(bar.getBoundingClientRect())
    const { left, width } = mark.getBoundingClientRect()
    const met = bar.contains(document.elementFromPoint(left + width / 2, middle(bar.getBoundingClientRect())))
    const moved = scroller.scrollTop
    scroller.scrollTop = 0
    if (hadNoTop) document.documentElement.style.removeProperty('--safe-top')
    return { met, moved }
  })
  check('what scrolls goes under the bar at the top', onTop.met && onTop.moved > 0, onTop)
  await button(rail, 'Clear all').click()
  await sound(run, 'the question before clearing')
  await shot('dark-clear-all')
  await dialog(page).getByRole('button', { name: /^Clear 3/ }).click()
  check('Clear all clears all', await until(async () => await rail.count() === 0))
  await page.locator('.toast button', { hasText: 'Undo' }).last().click()
  check('and can be undone too', await until(async () => await cards.count() === 3), await cards.count())
  await rail.locator('.going-play').first().click()
  await videoIs(page, () => document.querySelector('video').currentTime > 8)
  check('a card goes on where it was left', true)
}

/** Everything on the page of a title: asking for it, reading about it, sharing it. */
export async function wholeTitle(run) {
  const { page, origin, check, engine, api, context, shot } = run
  await begin(api, 'Night Ferry', 3)
  await page.goto(`${origin}/app`)
  await openPage(run, 'Browse')
  await page.locator('input[type=search]').fill('night fer')
  await until(async () => await page.locator('.title-card').count() === 1)
  await openTitle(page, 'Night Ferry')
  await page.locator('.episode').first().waitFor()
  check('a show has its episodes', await page.locator('.episode').count() === 3 && await page.getByText('3 of 8 episodes are ready').isVisible())
  const main = page.locator('.title-do .main')
  check('a show goes on with the episode that was begun', await until(async () => (await main.textContent()).trim() === 'Resume S1 E3'), await main.textContent())
  await main.click()
  await videoIs(page, () => document.querySelector('video').currentTime > 8)
  check('and at the place where it was left', true)
  await page.evaluate(() => history.back())
  await page.waitForFunction(() => !document.querySelector('.app-shell').inert)
  await button(page, 'Season 2').click()
  await page.getByText(/^Starts /).waitFor()
  check('a season that is not out says when it starts', await page.locator('.episode').count() === 0)
  await button(page, 'Season 1').click()
  await page.locator('.source h3', { hasText: 'Rotten Tomatoes' }).waitFor()
  check('critics are there to read', await page.locator('.source .quote').count() > 2)
  const captions = await page.locator('.source .quote figcaption').allTextContents()
  check('a day that came in words stays as it was written', captions.some((text) => text.endsWith('Aline Duarte, Northern PostYesterday'))
    && captions.some((text) => text.endsWith('Otis Reed, Frame by FrameDec 3, 2026'))
    && !captions.some((text) => /undefined|NaN/.test(text)), captions)
  const october = await page.evaluate(() => new Date().getFullYear()) === 2026 ? '2 October' : '2 October 2026'
  check('a calendar date includes the year outside the current year', ['Maren', 'Nadia Frost, The Evening Reel', 'Hugh Balint, Slow Cinema Weekly', 'lampkeeper']
    .every((by) => captions.some((text) => text.endsWith(by + october))), captions)
  const spoiler = page.locator('.spoiler').first()
  await spoiler.scrollIntoViewIfNeeded()
  await spoiler.click()
  check('a review that gives the story away waits for a tap', await until(async () => await page.locator('.spoiler').count() === 0))
  await button(page, 'Community').click()
  await page.locator('.quote').first().waitFor()
  await sound(run, 'a title')
  await shot('dark-title-reviews')
  await page.locator('.episode').nth(1).click()
  await videoIs(page, () => document.querySelector('video').currentTime > 0.1)
  await page.evaluate(() => history.back())
  await page.waitForFunction(() => !document.querySelector('.app-shell').inert)

  // Asked for by one browser each, since both are looking at the same Strimi.
  const wanted = engine === 'chromium' ? 'The Glass Meadow' : 'The Cartographer'
  await openPage(run, 'Browse')
  await page.locator('input[type=search]').fill(wanted)
  await openTitle(page, wanted)
  const spare = await heading(page, wanted).evaluate((title) => {
    const words = document.createRange()
    words.selectNodeContents(title)
    return title.getBoundingClientRect().right - words.getBoundingClientRect().right
  })
  check('a long name fits beside the poster', spare >= -1, spare)
  await button(page, 'Add to Strimi').click()
  await button(page, 'Cancel request').waitFor()
  check('a title can be asked for', await page.locator('.coming').isVisible(), await page.locator('.title-do').textContent())
  await shot('dark-title-asked')
  await openPage(run, 'Library')
  const row = page.locator('.request', { hasText: wanted })
  await row.waitFor()
  await sound(run, 'the library')
  await row.getByRole('button', { name: `Cancel request for ${wanted}` }).click()
  await said(page, 'Request cancelled')
  check('and not be wanted any more', await until(async () => await row.count() === 0))

  // A link that only works for people who have a place here.
  const shared = (await api('POST', '/api/share', { mediaType: 'movie', tmdbId: 9001, title: 'Harbor Lights', year: '2024' })).body
  await page.goto(origin + new URL(shared.url).pathname)
  check('a shared link opens the title', await until(async () => new URL(page.url()).pathname === '/app/title/movie/9001'), page.url())
  await page.locator('.title-page h1').waitFor()
  const stranger = await context.browser().newContext()
  try {
    const door = await stranger.newPage()
    await door.goto(origin + new URL(shared.url).pathname)
    await heading(door, 'Sign in').waitFor()
    const words = await door.locator('body').textContent()
    check('and tells a stranger nothing', !words.includes('Harbor') && !(await door.title()).includes('Harbor'), words)
    const code = await run.server.code(run.person)
    const instead = button(door, 'Use a code instead')
    if (await instead.count()) await instead.click()
    await door.locator('input[name=code]').fill(code)
    await button(door, 'Sign in').click()
    await door.locator('.title-page h1', { hasText: 'Harbor Lights' }).waitFor()
    check('until they sign in, and then it is there', new URL(door.url()).pathname === '/app/title/movie/9001', door.url())
  } finally {
    await stranger.close()
  }
}

/** Somebody who does not know what their TV has, and somebody who does. */
export async function connecting(run) {
  const { page, origin, check, shot } = run
  await page.goto(`${origin}/app`)
  await openPage(run, 'Connect')
  await heading(page, 'Connect a TV').waitFor()
  check('every kind of device is there', await page.locator('.tile').count() === 10, await page.locator('.tile').count())
  await page.getByRole('link', { name: 'Help me find the right setup' }).click()
  await heading(page, 'Do you see the Google Play Store?').waitFor()
  await sound(run, 'the first question')
  await shot('dark-connect-first')
  await page.getByRole('link', { name: /^No, I do not see it/ }).click()
  await heading(page, 'Which one looks like your TV?').waitFor()
  check('the second question shows six home screens', await page.locator('.screens .sketch').count() === 6)
  await sound(run, 'the second question')
  await shot('dark-connect-second')
  await page.getByRole('link', { name: /^None of these/ }).click()
  await heading(page, 'Use a streaming stick').waitFor()
  await page.goBack()
  await page.getByRole('link', { name: /^LG Apps/ }).click()
  await heading(page, 'Set up your LG TV').waitFor()
  await sound(run, 'the setup of a TV')
  const code = page.locator('input[name=tv-code]')
  await code.fill('111 111')
  await button(page, 'Sign in this device').click()
  await page.getByRole('alert').waitFor()
  check('a wrong code says so', (await page.getByRole('alert').textContent()).length > 10)
  await code.fill('123 456')
  await button(page, 'Sign in this device').click()
  await page.getByText('It is signed in').waitFor()
  check('the right one signs the TV in', true)
  await shot('dark-connect-done')

  await openPage(run, 'Home')
  await openPage(run, 'Connect')
  await page.locator('.tile', { hasText: 'Apple TV' }).click()
  check('an Apple TV has three apps to pick from', await page.locator('.app').count() === 3)
  await page.locator('.app', { hasText: 'Infuse' }).click()
  await page.getByText('The free plan plays standard 1080p video.').waitFor()
  await button(page, 'Create app sign-in').click()
  await button(page, 'Show password').waitFor()
  const password = page.locator('.copied', { hasText: 'Password' }).locator('dd')
  const hidden = await password.textContent()
  await button(page, 'Show password').click()
  check('the app sign-in is there to copy, and hidden until asked', /^•+$/.test(hidden) && !/•/.test(await password.textContent()))
  await button(page, 'Hide password').click()
  await sound(run, 'the app sign-in')
  await shot('dark-connect-app-sign-in')
}

/** The diary, the devices and the settings. */
export async function whatWasWatched(run) {
  const { page, origin, check, api, shot } = run
  await page.goto(`${origin}/app`)
  await openPage(run, 'Browse')
  await openTitle(page, 'Copper Weather')
  await button(page, 'Seen it').click()
  const stars = page.getByRole('slider', { name: 'Rating' })
  await stars.focus()
  for (let step = 0; step < 7; step += 1) await page.keyboard.press('ArrowRight')
  await button(page, 'Like').click()
  const review = page.getByLabel('Review', { exact: true })
  await review.fill('First draft')
  const spoiler = page.getByLabel('It gives the story away')
  const publish = page.getByLabel('Show my review to friends')
  await spoiler.check()
  await publish.check()
  await review.fill('')
  await review.fill('The rain came in the last minute.')
  check('rewriting a review keeps both choices', await spoiler.isChecked() && await publish.isChecked())
  await publish.uncheck()
  await sound(run, 'the diary page')
  await shot('dark-diary-entry')
  await button(page, 'Save').click()
  await said(page, 'Saved in your diary')
  const saved = (await api('GET', '/api/diary')).body.entries[0]
  check('a film goes into the diary with half stars', saved.rating === 3.5 && saved.liked && saved.reviewText === 'The rain came in the last minute.', saved)
  await openPage(run, 'You')
  const line = page.locator('.diary-line', { hasText: 'Copper Weather' })
  await line.waitFor()
  await sound(run, 'the diary')
  await line.click()
  await button(page, 'Take it out').click()
  check('it can be taken out', await until(async () => await line.count() === 0))
  await page.locator('.toast button', { hasText: 'Undo' }).last().click()
  check('and put back', await until(async () => await line.count() === 1))

  await page.locator('input[type=file]').setInputFiles({ name: 'diary.csv', mimeType: 'text/csv', buffer: Buffer.from('Date,Name,Year,Rating\n2026-11-02,Harbor Lights,2024,4\n2026-11-03,No Such Film At All,1999,2\n') })
  await dialog(page).getByText('No Such Film At All').waitFor()
  check('a file from elsewhere comes in, and says what was not found', await heading(page, '1 film came in').count() === 1, await dialog(page).textContent())
  await shot('dark-diary-import')
  await button(dialog(page), 'Done').click()
  // With another film below it, which moves up when this one goes.
  await line.click()
  await button(page, 'Take it out').click()
  check('one of several can be taken out', await until(async () => await line.count() === 0))
  await page.locator('.toast button', { hasText: 'Undo' }).last().click()
  check('and it is the one that comes back', await until(async () => await line.count() === 1))

  await page.getByRole('button', { name: 'Connect', exact: true }).click()
  await page.getByLabel('Letterboxd username').fill('harbourfan')
  await page.getByLabel('Password').fill('made-up')
  await button(dialog(page), 'Connect').click()
  await page.getByText('Connected as harbourfan').waitFor()
  await otherDiaryRefused(run)
  await otherDiaryHoldsOn(run)
  // If Letterboxd expires during an edit, the card updates on its own without reloading.
  await page.route('**/api/letterboxd/status', (route) => route.fulfill({ json: { connected: false, status: 'expired', username: 'harbourfan', autoLog: true } }))
  await line.click()
  await button(dialog(page), 'Save').click()
  await said(page, 'Saved in your diary')
  check('an expired sign-in updates the card without a reload', await until(async () => await page.getByText('Letterboxd signed you out. Connect again.').count() === 1 && await button(page, 'Disconnect').count() === 0))
  await page.unroute('**/api/letterboxd/status')
  await page.reload()
  await page.getByText('Connected as harbourfan').waitFor()
  await button(page, 'Disconnect').click()
  check('the other diary connects and disconnects', await until(async () => await page.getByText('Connected as').count() === 0))
  for (const status of ['expired', 'reconnect']) {
    await page.route('**/api/letterboxd/status', (route) => route.fulfill({ json: { connected: false, status, username: 'harbourfan', autoLog: true } }))
    await page.reload()
    await page.getByRole('region', { name: 'Letterboxd', exact: true }).waitFor()
    check(`somebody the other diary signed out hears so (${status})`, await page.getByText('Letterboxd signed you out. Connect again.').count() === 1)
    await page.unroute('**/api/letterboxd/status')
  }

  await button(page, 'Devices').click()
  await page.getByText('This device', { exact: true }).waitFor()
  check('devices are counted', await page.getByText('1 of 5').count() === 1)
  check('the last passkey cannot be removed', await button(page, 'Remove').count() === 0)
  await button(page, 'Add a phone or computer').click()
  await page.locator('.qr path').waitFor({ state: 'attached' })
  await sound(run, 'the code for another device')
  await shot('dark-add-device')
  await button(dialog(page), 'Close').click()

  await openSettings(run)
  // A browser that was told no does not ask again, so the page has to say it.
  const alerts = page.getByLabel('Alerts on this device')
  await page.getByRole('region', { name: 'Alerts', exact: true }).waitFor()
  check('this browser can have alerts', run.engine === 'webkit' || await alerts.count() === 1)
  if (await alerts.count()) {
    await page.evaluate(() => Object.defineProperty(Notification, 'permission', { configurable: true, get: () => 'denied' }))
    await alerts.click()
    await page.getByRole('status').filter({ hasText: 'Alerts are blocked in your browser settings.' }).waitFor()
    check('blocked alerts say so', await alerts.isChecked() === false)
    await shot('dark-alerts-blocked')
  }
  await choose(page, 'Off')
  check('alerts can be turned off', await until(async () => (await api('GET', '/api/me/alerts')).body.mode === 'off'))
  await choose(page, 'Match device')
  await page.emulateMedia({ colorScheme: 'light' })
  check('the theme can match the device', await until(() => page.evaluate(() => document.documentElement.dataset.theme === 'light')))
  await sound(run, 'the settings')
  await shot('light-settings-by-device')
}

/** Films the other diary did not take, sent once more by hand and by connecting again. */
async function otherDiaryRefused(run) {
  const { page, check, api, shot } = run
  const entries = async () => (await api('GET', '/api/diary')).body.entries
  const all = async (wanted) => {
    const known = await entries()
    return REFUSED.map((title) => known.find((one) => one.title === title)?.remoteStatus).join() === wanted
  }
  for (const title of REFUSED) await api('POST', '/api/diary', { tmdbId: FILMS.find((film) => film.name === title).id, title })
  check('three films did not get to the other diary', await until(() => all('failed,failed,failed')), await entries())
  await openPage(run, 'Browse')
  await openPage(run, 'You')
  const [byLine, byPage, byItself] = REFUSED
  const row = (title) => page.locator('.diary-month li', { hasText: title })
  await row(byLine).getByText('Reconnect Letterboxd to keep syncing.').waitFor()
  check('each says why, with a way to try again', await page.locator('.diary-month .not-sent').getByText('Try again').count() === 3)
  await sound(run, 'the diary with films that were not sent')
  await shot('dark-diary-not-sent')

  await button(row(byLine), `Try again to send ${byLine} to Letterboxd`).click()
  await said(page, `${byLine} is on Letterboxd`)
  check('one more try sends it', await until(async () => await row(byLine).locator('.not-sent').count() === 0) && await all('synced,failed,failed'))
  await row(byPage).locator('.diary-line').click()
  await dialog(page).getByText('Reconnect Letterboxd to keep syncing.').waitFor()
  await sound(run, 'the page of a film that was not sent')
  await shot('dark-diary-entry-not-sent')
  await button(dialog(page), `Try again to send ${byPage} to Letterboxd`).click()
  check('and so does one from the page of the film', await until(async () => await dialog(page).locator('.not-sent').count() === 0) && await all('synced,synced,failed'))
  await button(dialog(page), 'Close').click()

  await button(page, 'Disconnect').click()
  await button(page, 'Connect').click()
  await page.getByLabel('Letterboxd username').fill('harbourfan')
  await page.getByLabel('Password').fill('made-up')
  await button(dialog(page), 'Connect').click()
  await page.getByText('Connected as harbourfan').waitFor()
  check('connecting again sends the rest by itself', await until(() => all('synced,synced,synced')), await entries())
  check('and nothing is left to complain about', await until(async () => await row(byItself).locator('.not-sent').count() === 0))
}

/** A film that is taken out here, while its copy in the other diary stays. */
async function otherDiaryHoldsOn(run) {
  const { page, check, api, shot } = run
  const entry = async () => (await api('GET', '/api/diary')).body.entries.find((one) => one.title === HELD_ON_TO)
  await openPage(run, 'Browse')
  await openTitle(page, HELD_ON_TO)
  await button(page, 'Seen it').click()
  await button(page, 'Save').click()
  await said(page, 'Saved in your diary')
  check('a film goes to the other diary too', await until(async () => (await entry())?.inOtherDiary === true), await entry())
  // The page may show the diary as it was before the film got there.
  await page.route('**/api/diary', async (route) => {
    const response = await route.fetch()
    const diary = await response.json()
    await route.fulfill({ response, json: { ...diary, entries: diary.entries.map((one) => ({ ...one, inOtherDiary: false })) } })
  })
  await openPage(run, 'You')
  const line = page.locator('.diary-line', { hasText: HELD_ON_TO })
  await line.click()
  await button(page, 'Take it out').click()
  await said(page, 'Taken out here. Letterboxd did not accept this diary entry.')
  const still = page.getByRole('region', { name: 'Still on Letterboxd' })
  await still.getByText('Letterboxd did not accept this diary entry.').waitFor()
  check('a copy that would not go is said to be there still', await still.getByText(HELD_ON_TO).count() === 1 && await line.count() === 0)
  await sound(run, 'the diary with a copy left behind')
  await shot('dark-diary-left-behind')
  await button(still, `Take ${HELD_ON_TO} off Letterboxd`).click()
  await said(page, `${HELD_ON_TO} is off Letterboxd`)
  check('and is gone after another try', await until(async () => await still.count() === 0))
}

/** Signs in with a code while five devices are signed in, one of them a TV that others use too. */
export async function roomForOneMore(run) {
  const { page, context, origin, check, media, viewer, person, server, viewport, shot } = run
  media.addDevice(viewer, 'Infuse-Direct', 'Den', 2, ['jf-somebody-else'])
  for (const name of ['Bedroom', 'Kitchen', 'Office']) media.addDevice(viewer, 'Jellyfin Roku', name, 1)
  const kept = 'Other people use it too. Sign out on the device itself.'
  /** Only the TV that others use has no way to be signed out here. */
  const offers = async (where) => {
    const line = where.locator('.line', { hasText: 'Den' })
    await line.waitFor()
    return { said: await line.getByText(kept).count(), buttons: await line.getByRole('button').count(), others: await where.getByRole('button', { name: /^Sign out / }).count() }
  }
  const as = (seen, others) => seen.said === 1 && seen.buttons === 0 && seen.others === others
  await page.goto(`${origin}/app`)
  await openPage(run, 'You')
  await button(page, 'Devices').click()
  const listed = await offers(page.getByRole('region', { name: 'Signed in' }))
  check('a TV that others use says where to sign out', as(listed, 3), listed)
  await sound(run, 'devices with a TV that others use')
  await shot('dark-devices-shared')

  await openPage(run, 'Connect')
  await page.locator('.tile', { hasText: 'LG' }).click()
  await page.locator('input[name=tv-code]').fill('123 456')
  await button(page, 'Sign in this device').click()
  await dialog(page).waitFor()
  const forTv = await offers(dialog(page))
  check('nor is it offered to make room for a TV', as(forTv, 3), forTv)

  const other = await context.browser().newContext({ viewport, hasTouch: true, colorScheme: 'dark' })
  try {
    other.setDefaultTimeout(12_000)
    const door = await other.newPage()
    const atDoor = { ...run, page: door }
    await door.goto(`${origin}/app`)
    const byCode = button(door, 'Use a code instead')
    await heading(door, 'Sign in').waitFor()
    if (await byCode.count()) await byCode.click()
    await door.locator('input[name=code]').fill(await server.code(person, viewer))
    await button(door, 'Sign in').click()
    await heading(door, 'Too many devices').waitFor()
    const forCode = await offers(dialog(door))
    check('a code asks which device should make room', as(forCode, 4), forCode)
    const drawn = await dialog(door).locator('.line').evaluateAll((lines) => lines.map((line) => {
      const [glyph, end] = [line.querySelector('svg'), line.querySelector('button')].map((one) => one?.getBoundingClientRect())
      return { glyph: glyph.width, beside: !end || end.top < glyph.bottom }
    }))
    check('each is one line, with a small picture and its button beside it', drawn.length === 5 && drawn.every((line) => line.glyph === 24 && line.beside), drawn)
    await sound(atDoor, 'too many devices')
    await shot('dark-too-many-devices', door)
    await door.keyboard.press('Escape')
    await dialog(door).waitFor({ state: 'detached' })
    await button(door, 'Choose a device to sign out').click()
    await dialog(door).getByRole('button', { name: /^Sign out .*Kitchen/ }).click()
    await door.locator('.rail').first().waitFor()
    check('and lets them in once one has', true)
    const now = (await run.api('GET', '/api/devices')).body.devices
    check('with five devices again', now.length === 5 && now.every((device) => !device.name.includes('Kitchen')), now)
  } finally {
    await other.close()
  }
}

/** Exercise both sides of sign-in and removal against an isolated library. */
export async function coldEntry(run) {
  const { page, context, check, engine, shot } = run
  const media = await startMediaServer()
  const others = await startOtherServices()
  const port = await freePort()
  const origin = `http://localhost:${port}`
  const strimi = await startStrimi({ mediaOrigin: media.origin, port, more: { ...others.env, STRIMI_PUBLIC_URL: origin } })
  const cold = await context.browser().newContext({ viewport: run.viewport, colorScheme: 'light' })
  try {
    const cookie = await strimi.signIn('Timi', 'jf-timi')
    const [name, value] = cookie.split('=')
    await context.addCookies([{ name, value, url: origin, httpOnly: true, sameSite: 'Lax' }])
    const owner = client(strimi.origin, cookie)
    const { url: link } = (await owner('POST', '/api/manage/invites', { label: 'Test guest' })).body
    cold.setDefaultTimeout(12_000)
    const guest = await cold.newPage()
    const light = async (selector, state) => {
      const theme = await guest.locator(selector).evaluate((el) => {
        const style = getComputedStyle(el)
        return [style.colorScheme, style.backgroundColor, style.color]
      })
      check(state + ' uses the light palette', theme[0] === 'light' && theme[1] === 'rgb(246, 243, 238)' && theme[2] === 'rgb(27, 24, 21)', theme)
      await shot('cold-' + state, guest)
    }
    await measureSignIn(guest, origin, check, run.measured)
    await light('.entry', 'sign-in')
    // WebKit may expose PublicKeyCredential without a credentials container.
    if (engine === 'chromium') await guest.evaluate(() => {
      Object.defineProperty(navigator, 'credentials', { configurable: true, value: undefined })
    })
    await button(guest, 'Use your passkey').click()
    const guidance = await guest.getByRole('alert').innerText()
    check('unavailable passkey offers both ways back in', guidance.includes('one-time code') && guidance.includes('invite link'), guidance)
    await shot('cold-passkey', guest)
    await button(guest, 'Use a code instead').click()
    await guest.getByLabel('One-time code').waitFor()
    await guest.goto(link)
    await heading(guest, 'You are invited').waitFor()
    await light('.entry', 'invite')
    const pair = await guest.goto(origin + '/pair')
    await light('html', 'pair')
    const directions = ['Connect', 'Computer', 'Strimi Desktop', '6-digit code', 'Use a browser on this computer']
    const instructions = await guest.locator('main').innerText()
    check('signed-out pairing explains both desktop options', pair.status() === 401 && directions.every((step) => instructions.includes(step)), instructions)
    await guest.getByRole('link', { name: 'Sign in to Strimi' }).click()
    await heading(guest, 'Sign in').waitFor()
    await page.goto(origin + '/app/connect')
    await page.getByRole('link', { name: 'Computer', exact: true }).click()
    await page.locator('.app', { hasText: 'Strimi Desktop' }).click()
    await page.locator('input[name=tv-code]').waitFor()
    const guide = await page.locator('.steps').innerText()
    check('the desktop guide gives the same directions beside the code field', directions.every((step) => guide.includes(step)), guide)
    await button(page, 'Sign in this device').scrollIntoViewIfNeeded()
    await shot('desktop-guide')

    await page.goto(`${origin}/app/title/movie/9004`)
    await button(page, 'Remove').click()
    await shot('dark-remove')
    const { itemId } = (await owner('GET', '/api/library/items')).body.items.find((item) => item.title === 'Nine Quiet Rooms')
    const { leaseId } = (await owner('POST', '/api/watch/leases', { itemId, maxBitrate: 4_000_000 })).body
    await button(dialog(page), 'Remove from Strimi').click()
    await said(page, 'Someone is watching this now.')
    check('a removal refusal has no sheet underneath it', await dialog(page).count() === 0)
    await shot('dark-remove-refused')
    await owner('POST', `/api/watch/leases/${leaseId}/revoke`)
    await page.locator('.toast').last().waitFor({ state: 'hidden' })
    await button(page, 'Remove').click()
    await button(dialog(page), 'Remove from Strimi').click()
    await said(page, 'Strimi can only remove titles when it manages all their files.')
    await shot('unmanaged-removal')
    const left = (await owner('GET', '/api/library/items')).body.items
    check('an unmanaged movie stays in the library', left.some((item) => item.itemId === itemId) &&
      !media.requests.some((request) => request.method === 'DELETE' && request.url.pathname.startsWith('/Items/')))
    check('no server error was logged', strimi.errors.length === 0, strimi.errors)
  } finally {
    await cold.close()
    await strimi.stop()
    await Promise.all([media.close(), others.close()])
  }
}

/** The owner lets somebody in and looks after them. */
export async function runningIt(run) {
  const { page, context, check, engine, shot } = run
  const media = await startMediaServer()
  const others = await startOtherServices()
  const port = await freePort()
  // Passkeys belong to a name, and an address made of numbers is not one.
  const origin = `http://localhost:${port}`
  const strimi = await startStrimi({ mediaOrigin: media.origin, port, more: { ...others.env, STRIMI_PUBLIC_URL: origin } })
  const own = { ...run, origin }
  const guests = []
  const comeIn = async (address, authenticator) => {
    const guest = await context.browser().newContext({ viewport: run.viewport })
    guests.push(guest)
    guest.setDefaultTimeout(12_000)
    const door = await guest.newPage()
    if (authenticator) {
      const devtools = await guest.newCDPSession(door)
      await devtools.send('WebAuthn.enable')
      await devtools.send('WebAuthn.addVirtualAuthenticator', {
        options: { protocol: 'ctap2', transport: 'internal', hasResidentKey: true, hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: true },
      })
    }
    await door.goto(address)
    return door
  }
  try {
    const cookie = await strimi.signIn('Timi', 'jf-timi')
    const [name, value] = cookie.split('=')
    await context.addCookies([{ name, value, url: origin, httpOnly: true, sameSite: 'Lax' }])
    await page.goto(`${origin}/app`)
    const recent = page.getByRole('region', { name: 'Recently added' })
    await recent.waitFor()
    check('the owner sees who added a title', await recent.getByText('Added by Timi').count() >= 1)
    const { mode } = (await client(strimi.origin, cookie)('GET', '/api/capabilities')).body
    await openPage(own, 'You')
    const friends = page.getByRole('link', { name: 'Friends', exact: true })
    check('an owner who is alone here can get to Friends', mode === 'solo' && await until(() => friends.isVisible()), mode)
    await shot('dark-you-alone')
    await friends.click()
    await heading(page, 'Friends').waitFor()
    check('and invite the first one', await until(() => button(page, 'Invite a friend').isVisible()))
    await strimi.signIn('Ada', 'jf-ada')
    await page.reload()
    await page.locator('.person', { hasText: 'Ada' }).waitFor()
    await sound(own, 'friends')
    const limits = page.getByLabel('Devices at once')
    await page.locator('.person', { hasText: 'Timi' }).first().click()
    await page.getByLabel('Name', { exact: true }).waitFor()
    check('an owner has no number of devices to choose', await limits.count() === 0)
    await page.keyboard.press('Escape')
    await dialog(page).waitFor({ state: 'detached' })
    await page.locator('.person', { hasText: 'Ada' }).click()
    check('a friend has', await until(async () => await limits.count() === 1))
    await page.keyboard.press('Escape')
    await dialog(page).waitFor({ state: 'detached' })
    await button(page, 'Invite a friend').click()
    await page.getByLabel('Their name').fill('Kemi')
    await button(page, 'Make the link').click()
    const link = await page.locator('.link-text').textContent()
    await sound(own, 'an invite')
    await shot('dark-invite-made')
    await button(dialog(page), 'Close').click()
    check('an invite is listed until it is used', await page.locator('.line', { hasText: 'Kemi' }).count() === 1)

    const invitedTo = run.size === 'desktop' ? '/app/title/movie/9001?shared=1#cast' : '/app'
    // The public shortcut redirects to the app without a query. Cover both entry points.
    const invite = new URL(link)
    if (run.size === 'desktop') {
      invite.pathname = '/app' + invite.pathname
      invite.searchParams.set('next', invitedTo)
    }
    const door = await comeIn(invite.href, engine === 'chromium')
    await heading(door, 'You are invited').waitFor()
    check('the invite knows who it is for', await door.getByLabel('Your name').inputValue() === 'Kemi')
    if (engine === 'chromium') {
      await button(door, 'Join with a passkey').click()
      await door.locator(run.size === 'desktop' ? '.title-page h1' : '.rail').first().waitFor()
      check('a friend joins with a passkey at the intended page', door.url() === origin + invitedTo)
      const kemi = { ...own, page: door }
      await openSettings(kemi)
      await button(door, 'Sign out here').click()
      await button(door, 'Use your passkey').click()
      await door.locator('.rail').first().waitFor()
      check('and signs in with it again', true)
      await openPage(kemi, 'You')
      await button(door, 'Devices').click()
      const answer = door.waitForResponse((one) => one.url().endsWith('/devices/add-link'))
      await button(door, 'Add a phone or computer').click()
      const { url } = await (await answer).json()

      await page.reload()
      await page.locator('.person', { hasText: 'Kemi' }).click()
      await page.getByLabel('Devices at once').selectOption('1')
      await said(page, 'Limit changed')
      await shot('dark-friend')
      await button(dialog(page), 'Close').click()
      const second = await comeIn(url, true)
      await button(second, 'Sign in on this device').click()
      await heading(second, 'Too many devices').waitFor()
      check('a code does not stay in the address', new URL(second.url()).hash === '', second.url())
      await dialog(second).getByRole('button', { name: /^Sign out/ }).click()
      await second.locator('.rail').first().waitFor()
      check('one device makes room for another', true)
      const onSecond = { ...own, page: second }
      await openPage(onSecond, 'You')
      await button(second, 'Devices').click()
      const keys = second.getByRole('region', { name: 'Passkeys' }).locator('.line')
      check('there is a passkey for each device', await until(async () => await keys.count() === 2), await keys.count())
      const removeKey = () => keys.first().getByRole('button', { name: /^Remove/ }).click()
      await removeKey()
      await sound(onSecond, 'the question before a passkey goes')
      await button(dialog(second), 'Keep it').click()
      check('a passkey stays when somebody thinks again', await keys.count() === 2)
      await removeKey()
      await button(dialog(second), 'Remove passkey').click()
      await said(second, 'Passkey removed')
      check('and goes when they are sure, but never the last one', await until(async () => await keys.count() === 1 && await keys.getByRole('button').count() === 0))
      await door.reload()
      await heading(door, 'Sign in').waitFor()
      check('and the one before is out', true)
    }
    await page.goto(`${origin}/app/manage?tab=sign-ins`)
    await page.locator('.line', { hasText: 'Signed in' }).first().waitFor()
    const happened = await page.locator('.line .what').allTextContents()
    if (engine === 'chromium') check('joining is in plain words', happened.some((line) => line.includes('Kemi') && line.includes('Joined from an invite')), happened)
    check('no sign-in shows a name from inside the program', !happened.some((line) => /[a-z]_[a-z]|register|revoked/.test(line)), happened)
    await sound(own, 'the sign-ins')
    await shot('dark-sign-ins')

    check('no server error was logged', strimi.errors.length === 0, strimi.errors)
  } finally {
    await Promise.all(guests.map((guest) => guest.close()))
    await strimi.stop()
    await Promise.all([media.close(), others.close()])
  }
}

/** Without a catalog, critics or requests, nothing is offered that would not work. */
export async function onItsOwn(run) {
  const { page, origin, check, shot, problems, api } = run
  await page.goto(`${origin}/app`)
  await page.locator('.rail').first().waitFor()
  await openPage(run, 'Browse')
  await page.locator('.title-card').first().waitFor()
  check('Browse is the library', await button(page, 'Trending').count() === 0 && await page.getByText('Scored 70+').count() === 0)
  await sound(run, 'Browse without a catalog')
  await openTitle(page, 'Harbor Lights')
  await page.locator('.title-do .main').waitFor()
  check('a title has no dead controls', await button(page, 'Add to Strimi').count() === 0 && await page.locator('.source').count() === 0)
  await shot('dark-solo-title')
  await begin(api, 'Night Ferry', 2)
  await openPage(run, 'Browse')
  await openTitle(page, 'Night Ferry')
  const main = page.locator('.title-do .main')
  check('a show goes on with the episode that was begun', await until(async () => (await main.textContent()).trim() === 'Resume S1 E2'), await main.textContent())
  await openPage(run, 'Library')
  await page.locator('.title-card').first().waitFor()
  check('Library has no requests', await page.locator('.request').count() === 0)
  await openPage(run, 'You')
  await page.getByRole('heading', { name: 'Your diary as a file' }).waitFor()
  check('the diary has no other diary to connect', await heading(page, 'Letterboxd').count() === 0)
  await shot('dark-solo-you')
  check('no errors in the console', problems.length === 0, problems)
}

/** Sparse pages and optional fields can arrive independently of a server upgrade. */
export async function catalogUpdates(run) {
  const { page, origin, check } = run
  const pages = []
  await page.route('**/api/catalog/browse?*', async (route) => {
    const number = Number(new URL(route.request().url()).searchParams.get('page'))
    pages.push(number)
    await route.fulfill({ json: { items: [], nextPage: number < 21 ? number + 4 : null } })
  })
  await page.goto(`${origin}/app/browse?good=1`)
  const more = button(page, 'Show more')
  await more.waitFor()
  await page.waitForTimeout(450)
  check('a sparse shelf stops with Show more still in view', pages.length <= 2 && await more.isVisible(), pages)
  const count = pages.length
  await more.click()
  check('a tap asks for one more batch', await until(() => pages.length === count + 1), pages)

  await page.route('**/api/catalog/tv/9101', async (route) => {
    const response = await route.fetch()
    const title = await response.json()
    title.overview = null
    Object.assign(title.library.seasons[1], { availableCount: null, released: true, status: 'none' })
    await route.fulfill({ response, json: title })
  })
  await page.route('**/api/requests', (route) => route.fulfill({
    status: 409, json: { error: { code: 'unwatched_limit', message: 'Watch a title first.' } },
  }))
  await page.goto(`${origin}/app/title/tv/9101`)
  await button(page, 'Season 2').click()
  check('scores still appear without an overview', await page.locator('.scores .score').isVisible())
  await button(page, 'Get Season 2').click()
  await dialog(page).getByText('Watch a title first.').waitFor()
  check('a season with no count offers the same way out at the limit', await button(dialog(page), 'See what is waiting').isVisible())

  await page.route('**/api/catalog/movie/9001', async (route) => {
    const response = await route.fetch()
    const title = await response.json()
    title.library.available = false
    Object.assign(title.request, { phase: 'downloading', secondsLeft: 840 })
    await route.fulfill({ response, json: title })
  })
  await page.goto(`${origin}/app/title/movie/9001`)
  await page.locator('.coming').waitFor()
  check('the title says how long is left', await page.getByText('About 14 min left').isVisible())

  await page.route('**/api/library/items', async (route) => {
    const response = await route.fetch()
    const library = await response.json()
    library.items[0].title = 'Attack on Titan'
    library.items[1].title = 'River'
    await route.fulfill({ response, json: library })
  })
  await page.goto(`${origin}/app/library`)
  const search = page.getByRole('searchbox', { name: 'Find in the library' })
  const titles = () => page.locator('.grid .title-card .name').allTextContents()
  await search.fill('AOT')
  check('Library finds Attack on Titan by its initials', (await titles()).join() === 'Attack on Titan')
  await search.fill('AO')
  check('two initials do not match part of a longer name', !(await titles()).includes('Attack on Titan'))
  await search.fill('a')
  check('one letter still needs a literal match', (await titles()).includes('Attack on Titan') && !(await titles()).includes('River'))
}
