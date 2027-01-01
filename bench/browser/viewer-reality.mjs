import { withRefill } from '../lib/refill.mjs'
import { gzipSync } from 'node:zlib'
import { SHELL_BUDGET } from '../../scripts/quality/check-bundle-budget.mjs'
import { viewerEndpoints } from '../lib/media-server.mjs'
import { ITEMS } from '../lib/world.mjs'
import { choose, panel, press, until } from './one-thing.mjs'

const button = (page, name) => page.getByRole('button', { name, exact: true })
const watch = '/app/watch/' + ITEMS[0].Id
const save = 'Save a passkey on this device'

export async function measureSignIn(page, origin, check, measured) {
  const requests = []
  const capture = (request) => requests.push(request)
  page.on('request', capture)
  await page.goto(origin + '/app')
  await page.getByRole('heading', { name: 'Sign in', exact: true }).waitFor()
  page.off('request', capture)
  const files = []
  for (const request of requests) {
    const response = await request.response()
    if (!response) throw new Error('Missing response for ' + request.resourceType())
    if (!/^(?:text\/(?:html|css|javascript)|application\/javascript)\b/i.test(response.headers()['content-type'])) continue
    files.push({ path: new URL(request.url()).pathname, bytes: gzipSync(await response.body(), { level: 9 }).length })
  }
  const total = files.reduce((sum, file) => sum + file.bytes, 0)
  measured.signedOut = { files, total }
  console.log('Signed-out /app gzip-9', measured.signedOut)
  check('signed-out first visit fits the shell budget', files.some((file) => file.path === '/app') &&
    files.some((file) => file.path.endsWith('.js')) && files.some((file) => file.path.endsWith('.css')) && total < SHELL_BUDGET, measured.signedOut)
}

/** Real code sign-in, media and navigation. The platform authenticator is simulated. */
export async function viewerEntry({ page, context, origin, check, person, server, outside, engine, measured }) {
  if (engine === 'chromium') {
    await context.clearCookies()
    await measureSignIn(page, origin, check, measured)
  }
  const state = await viewerEndpoints(page)
  await page.addInitScript(() => {
    window.PublicKeyCredential ??= class {}
    Object.defineProperty(navigator, 'credentials', { configurable: true, value: {
      create: async ({ publicKey }) => {
        window.created = publicKey.challenge[0] === 1 && publicKey.user.id[0] === 2
        const buffer = new Uint8Array([1]).buffer
        return { id: 'test', type: 'public-key', rawId: buffer, response: { clientDataJSON: buffer, attestationObject: buffer } }
      },
    } })
  })
  const enter = async (path, next) => {
    await context.clearCookies()
    await page.goto(origin + path)
    if (path.startsWith(watch)) await button(page, 'Sign in').click()
    await page.getByRole('heading', { name: 'Sign in' }).waitFor()
    if (next) check('keeps ' + next + ' for after sign-in', new URL(page.url()).searchParams.get('next') === next)
    const instead = button(page, 'Use a code instead')
    if (await instead.count()) await instead.click()
    await page.locator('[name=code]').fill(await server.code(person))
    await button(page, 'Sign in').click()
  }
  await enter('/app#/quickconnect?code=123456', '/app/connect?code=123456')
  const digits = page.locator('[name=tv-code]')
  await digits.waitFor()
  check('TV scan opens Connect with confirmation focused', await digits.inputValue() === '123456' &&
    await page.locator('.code-form button').evaluate((el) => document.activeElement === el) && new URL(page.url()).pathname === '/app/connect')
  await button(page, 'Not now').click()
  check('the passkey reminder can be dismissed', await button(page, save).count() === 0)
  await page.goto(origin + '/app/you?tab=settings')
  await button(page, save).click()
  await page.getByText('Passkey saved on this device').waitFor()
  check('the current device completes both passkey steps', await page.evaluate(() => window.created) &&
    state.calls[0]?.path === 'passkeys/add/start' && state.calls[1]?.path === 'passkeys/add/finish' &&
    state.calls[1].body.ceremony === 'test' && state.calls[1].body.response.response.attestationObject === 'AQ')
  await page.goto(origin + '/app/manage')
  await page.locator('.person', { hasText: 'Jo' }).click()
  await page.locator('dialog[open]').waitFor()
  check('admin cannot issue the owner a code', !await button(page, 'Make sign-in code').count())
  await button(page, 'Close').click()
  await page.locator('.person', { hasText: 'Mira' }).click()
  await button(page, 'Make sign-in code').click()
  await button(page, 'Copy').waitFor()
  check('admin can make a one-time code for a friend', state.calls.at(-1).path === 'manage/users/one/sign-in-code' &&
    await page.locator('dialog[open] strong').textContent() === 'TEST-ONLY')
  const target = watch + '?test=1#here'
  await enter(target, target)
  await page.waitForFunction(() => document.querySelector('video').currentTime > 0)
  check('watch resumes at the complete address', page.url() === origin + target)
  await press(page, 'Back')
  await page.waitForFunction(() => !document.querySelector('.app-shell').inert)
  await enter('/app?next=//evil.com')
  await page.locator('.rail').first().waitFor()
  check('a protocol-relative destination is discarded', page.url() === origin + '/app' && !outside.length)
  await page.route('**/api/invites/test', (route) => route.fulfill({ json: { valid: true, label: 'Mira' } }))
  const title = '/app/title/movie/9001?from=share#cast'
  await page.goto(origin + '/app/invite/test?next=' + encodeURIComponent(title))
  await button(page, 'Sign out to use this invite').click()
  await button(page, 'Join with a passkey').waitFor()
  check('switching accounts keeps the invitation', new URL(page.url()).pathname === '/app/invite/test' && await page.getByLabel('Your name').inputValue() === 'Mira')
  await button(page, 'Sign in instead').click()
  await button(page, 'Use a code instead').click()
  await page.locator('[name=code]').fill(await server.code(person))
  await button(page, 'Sign in').click()
  await page.locator('.title-page').waitFor()
  check('the shared title survives account switching', page.url() === origin + title)
}

export async function viewerRequests({ page, origin, check, shot }) {
  const state = await viewerEndpoints(page)
  state.role = 'owner'
  await page.goto(origin + '/app/title/movie/9001')
  await button(page, 'Problem with video').click()
  await button(page, 'Replace copy').click()
  check('replacement waits for confirmation', !state.calls.length)
  await button(page, 'Confirm replacement').click()
  await page.getByText('Someone is watching right now. Try again when playback stops.', { exact: true }).waitFor()
  check('an active viewer protects the movie', state.calls[0].path === 'media/replace' &&
    JSON.stringify(state.calls[0].body) === JSON.stringify({ mediaType: 'movie', tmdbId: 9001 }))
  await shot('replacement-refused')
  state.conflict = { code: 'copy_unavailable', message: 'This copy cannot be replaced safely.' }
  await button(page, 'Confirm replacement').click()
  const alert = page.getByRole('alert')
  await page.getByText(state.conflict.message, { exact: true }).waitFor()
  check('unsafe replacement shows its own reason', await alert.textContent() === state.conflict.message)
  state.conflict = null
  await button(page, 'Confirm replacement').click()
  await page.getByText('Replacement requested').waitFor()
  state.role = 'friend'
  await page.goto(origin + '/app/library')
  const pending = page.locator('.request', { hasText: 'Small Hours' })
  await pending.waitFor()
  check('a playable show can have an empty requested season', await button(page, 'Watch Small Hours').isVisible() &&
    await pending.locator('.state').textContent() === 'Looking for it' && !(await pending.innerText()).includes('Ready · 0 of 5 episodes'))
  await button(page, 'Leave request').click()
  await page.getByText(/You can ask for one more/).waitFor()
  check('withdrawal frees a slot and leaves the shared job', await page.locator('.request', { hasText: 'The Understudy' }).isVisible() &&
    !await button(page, 'Leave request').count() && state.calls.at(-1).body.tmdbId === 9023)
  state.joined = true
  await page.goto(origin + '/app/title/movie/9023')
  await button(page, 'Leave request').click()
  await button(page, 'Leave request').waitFor({ state: 'detached' })
  check('a shared title can also be left on its page', !state.joined)
  await page.goto(origin + '/app/title/tv/9101')
  await page.getByText('3 of 8 episodes are ready').waitFor()
  await button(page, 'Get remaining episodes').click()
  await button(page, 'Cancel request').waitFor()
  check('refill keeps all three episode buttons and offers cancellation', await page.locator('button.episode:visible').count() === 3 &&
    !await button(page, 'Get remaining episodes').count())
  await shot('partial-refill')
  const last = state.calls.at(-1)
  check('only the partial season is requested', last.path === 'requests' && last.body.tmdbId === 9101 && last.body.seasons.join() === '1')
  await page.locator('.episode').first().click()
  await page.waitForFunction(() => document.querySelector('video').currentTime > 0.5)
  await press(page, 'Pause')
  await press(page, 'Problem with video')
  check('friends can report but cannot replace', !await button(page, 'Replace copy').count())
  await page.getByLabel('What went wrong?').selectOption({ label: 'No audio or wrong language' })
  await page.getByLabel('Note (optional)').fill('Silent opening')
  await button(page, 'Send report').click()
  await page.getByText('Problem reported').waitFor()
  const { path, body } = state.calls.at(-1)
  check('reports the playing episode and position', path === 'media/report' && body.tmdbId === 9101 && body.mediaType === 'tv' &&
    body.seasonNumber === 1 && body.episodeNumber === 1 && body.note === 'Silent opening' && body.reason === 'No audio or wrong language' &&
    body.positionMs === await page.locator('video').evaluate((video) => Math.round(video.currentTime * 1000)) && body.positionMs >= 500)
}

export async function viewerPlayback({ page, origin, check, problems, shot }) {
  const state = await viewerEndpoints(page)
  await page.addInitScript(() => {
    window.rows = {}
    HTMLVideoElement.prototype.webkitShowPlaybackTargetPicker = () => { window.picked = true }
    const paint = CanvasRenderingContext2D.prototype.fillText
    CanvasRenderingContext2D.prototype.fillText = function (text, x, y, ...args) {
      if (text.startsWith('Row')) window.rows[text] = y
      if (window.failPaint) throw new Error('Renderer unavailable')
      return paint.call(this, text, x, y, ...args)
    }
  })
  const fonts = new Set()
  await page.route(/\/font\.woff2?$/, (route) => {
    fonts.add(route.request().url().split('.').at(-1))
    return route.fulfill({ body: '' })
  })
  let invalidScript = false
  await page.route('**/subtitles.ass', async (route) => {
    if (invalidScript) return route.fulfill({ body: 'No cues' })
    const response = await route.fetch()
    const rows = [4, 5, 6].map((n) => `Dialogue: 0,0:00:00.00,0:00:23.80,Speech,,0,0,0,,{\\an${n}}Row${n}`)
    await route.fulfill({ response, body: (await response.text()) + '\n' + rows.join('\n') + '\n' })
  })
  await page.goto(origin + watch)
  const video = page.locator('video')
  const loaded = () => page.waitForFunction(() => {
    const video = document.querySelector('video')
    return video !== null && video.readyState >= 3 && !video.seeking && video.currentTime > 0.4
  })
  await loaded()
  await press(page, 'Pause')
  await video.evaluate((el) => { el.currentTime = 3 })
  await loaded()
  const sound = () => video.evaluate((el) => [el.volume, el.muted])
  await press(page, 'Mute')
  check('mute button silences playback', (await sound())[1])
  await page.keyboard.press('m')
  check('M restores sound', !(await sound())[1])
  const volume = page.getByRole('slider', { name: 'Volume' })
  await volume.fill('50')
  await page.keyboard.press('ArrowUp')
  await page.waitForFunction(() => document.querySelector('.volume').value === '60')
  const raised = (await sound())[0]
  check('volume slider and keyboard share the same value', Math.abs(raised - 0.6) < 1e-6 && await volume.inputValue() === '60', raised)
  for (let i = 0; i < 7; i++) await page.keyboard.press('ArrowDown')
  check('volume stops at zero', (await sound())[0] === 0)
  for (let i = 0; i < 11; i++) await page.keyboard.press('ArrowUp')
  check('volume stops at one and restores sound', (await sound()).join() === '1,false')
  await video.evaluate((el) => el.dispatchEvent(Object.assign(new Event('webkitplaybacktargetavailabilitychanged'), { availability: 'available' })))
  await press(page, 'AirPlay')
  check('AirPlay opens the native picker', await page.evaluate(() => window.picked))
  const native = await page.locator('video track').evaluateAll((els) => els.map((el) => [el.label, el.srclang, el.src.endsWith('.vtt')]))
  check('all three readable tracks have labeled native captions', native.length === 3 && native.every(([name, lang, vtt]) => name && lang && vtt))
  await panel(page, 'Subtitles and sound')
  const track = (name) => page.getByRole('radio', { name, exact: true }).first()
  const switchTo = async (name, expected) => {
    const old = await video.evaluate((el) => el.currentSrc)
    await choose(page, name)
    await page.waitForFunction((old) => document.querySelector('video').currentSrc !== old, old)
    await loaded()
    check(name + ' selects ' + expected, await track(expected).isChecked() && await video.evaluate((el) => el.paused))
  }
  check('English starts with forced signs', await track('Signs').isChecked())
  await switchTo('Japanese', 'Dialogue')
  await switchTo('English', 'Signs')
  await choose(page, 'Off')
  await switchTo('Japanese', 'Off')
  await choose(page, 'English, Styled')
  await page.waitForFunction(() => Object.keys(window.rows).length === 3)
  const rows = await page.evaluate(() => Object.values(window.rows))
  check('middle cues have separate baselines', rows[1] - rows[0] > 10 && rows[2] - rows[1] > 10, rows)
  check('both web font extensions reach the attachment loader', await until(() => fonts.has('woff') && fonts.has('woff2')))
  await shot('middle-cues')
  await page.evaluate(() => { window.failPaint = true; document.querySelector('video').currentTime = 9.5 })
  await choose(page, 'Off')
  await choose(page, 'English, Styled')
  await page.locator('.over-picture p').first().waitFor()
  check('a renderer exception switches to readable WebVTT', await track('Plain').isChecked() && await page.locator('canvas').isHidden())
  invalidScript = true
  await page.evaluate(() => { window.failPaint = false })
  // Fallback may already have reset the radio when the click returns.
  const unreadable = page.waitForResponse('**/subtitles.ass')
  await track('Styled').click({ force: true })
  await unreadable
  await page.locator('.over-picture p').first().waitFor()
  check('an unreadable script falls back during initialization', await track('Plain').isChecked() && await page.locator('canvas').isHidden())
  await page.keyboard.press('Escape')
  const before = state.leases.length
  const drop = () => video.evaluate((el) => {
    Object.defineProperty(el, 'error', { configurable: true, value: { code: MediaError.MEDIA_ERR_NETWORK } })
    el.dispatchEvent(new Event('error'))
    delete el.error
  })
  const old = await video.evaluate((el) => el.currentSrc)
  await drop()
  await page.waitForFunction((old) => document.querySelector('video').currentSrc !== old, old)
  await loaded()
  check('one replacement resumes at the paused position', state.leases.length === before + 1 && state.leases.at(-1).replaces &&
    await video.evaluate((el) => el.paused && Math.abs(el.currentTime - 9.5) < 0.5))
  await drop()
  await page.locator('.notice[role=alert]').waitFor()
  check('another failure offers manual retry without a loop', state.leases.length === before + 1 && await button(page, 'Play again').isVisible())
  check('no player console errors', !problems.length, problems)
}

/** Two independent signed-in browsers. All changes go through visible controls. */
export async function viewerSharing({ page: a, context, media, check, shot, viewport, engine }) {
  await withRefill(media.origin, async (server, feed) => {
    const other = await context.browser().newContext({ viewport, isMobile: true, hasTouch: true })
    other.setDefaultTimeout(12_000)
    const b = await other.newPage()
    const title = (kind, id) => server.origin + '/app/title/' + kind + '/' + id
    const movie = title('movie', 8002)
    const show = title('tv', 9101)
    const enter = async (page, name) => {
      await page.goto(movie)
      await page.getByRole('heading', { name: 'Sign in' }).waitFor()
      const instead = button(page, 'Use a code instead')
      if (await instead.count()) await instead.click()
      await page.locator('[name=code]').fill(await server.code(name, 'jf-' + engine + '-' + name))
      await button(page, 'Sign in').click()
      await page.locator('.title-page').waitFor()
    }
    const add = async () => {
      await button(a, 'Add to Strimi').click()
      await button(a, 'Cancel request').waitFor()
    }
    const share = async (status, subject) => {
      await button(b, 'I want this too').click()
      await button(b, 'Leave request').waitFor()
      await a.reload()
      await button(a, 'Leave request').waitFor()
      check(subject + ' is shared privately', !await button(a, 'Cancel request').count() &&
        !await a.getByText(/^Added by /).count() && !await b.getByText(/^Added by /).count())
      await button(a, 'Leave request').click()
      await a.getByText('You left the request').waitFor()
      await b.reload()
      await button(b, 'Cancel request').waitFor()
      check(subject + ' continues for the other friend', await b.getByText(status, { exact: true }).isVisible() &&
        !await button(b, 'Leave request').count() && !await b.getByText(/^Added by /).count())
    }
    try {
      await enter(a, 'Ada')
      await add()
      for (const id of [8003, 8004, 8005, 8006]) {
        await a.goto(title('movie', id))
        await add()
      }
      await a.goto(server.origin + '/app/library')
      await a.getByText(/You have 5 titles waiting/).waitFor()
      await a.goto(movie)
      await enter(b, 'Ben')
      await button(b, 'I want this too').waitFor()
      if (engine === 'chromium') await shot('join-movie', b)
      await share('Looking for it', 'pending movie')
      check('the second friend keeps the arrival alert', await button(b, 'Tell me').getAttribute('aria-pressed') === 'true')
      await a.goto(server.origin + '/app/library')
      await a.getByText(/You can ask for one more/).waitFor()
      await a.goto(title('movie', 8007))
      await add()
      check('the freed fifth place accepts another title', await button(a, 'Cancel request').isVisible())
      await button(a, 'Cancel request').click()
      await button(a, 'Add to Strimi').waitFor()
      const player = await other.newPage()
      await player.goto(show)
      await player.locator('button.episode').first().click()
      await player.waitForFunction(() => document.querySelector('video')?.currentTime > 0.5)
      await press(player, 'Pause')
      const position = await player.locator('video').evaluate((v) => v.currentTime)
      for (const downloading of [false, true]) {
        feed.downloading = downloading
        feed.searches.length = 0
        await a.goto(show)
        await button(a, 'Get remaining episodes').click()
        await button(a, 'Cancel request').waitFor()
        const status = downloading ? 'Downloading' : 'Looking for it'
        await a.getByText(status, { exact: true }).waitFor()
        await b.goto(show)
        await button(b, 'I want this too').waitFor()
        if (downloading) await shot('indexed-refill')
        await share(status, status + ' refill')
        // The request controls return before the separate episode list after reload.
        await b.locator('button.episode').nth(2).waitFor()
        check(status + ' keeps the indexed episodes and work intact', await b.locator('button.episode:visible').count() === 3 &&
          feed.searches.join() === (downloading ? '4,5' : '4') && [...feed.queue].join() === (downloading ? '4,5' : ''), feed.searches)
        await button(b, 'Cancel request').click()
        await button(b, 'Get remaining episodes').waitFor()
        check(status + ' stops only the refill', await until(() => feed.queue.size === 0) && await b.locator('button.episode:visible').count() === 3)
      }
      check('the playback lease survived both cancellations', server.openLeases('Ben') === 1)
      await player.bringToFront()
      await press(player, 'Play')
      await player.waitForFunction((at) => document.querySelector('video').currentTime > at + 0.5, position)
      check('the original episode resumes in place', server.openLeases('Ben') === 1)
      check('the private request server stayed healthy', !server.errors.length, server.errors)
    } finally {
      await other.close()
    }
  })
}
