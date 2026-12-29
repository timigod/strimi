import { choose, panel, press } from './one-thing.mjs'

/**
 * Linux WebKit uses MediaSource. Supply the native media events separately,
 * keeping the real app, network requests, lease replacement and controls.
 */
export async function nativePlayback({ page, origin, check, problems }) {
  await page.addInitScript(() => {
    const media = HTMLVideoElement.prototype
    const events = []
    const state = window.native = { events, loads: 0, paused: true, time: 0, ready: 0, wireless: false }
    const fire = (name) => document.querySelector('video').dispatchEvent(new Event(name))
    state.metadata = () => {
      state.ready = 4
      events.push('metadata')
      fire('loadedmetadata')
      fire('seeked')
    }
    media.canPlayType = (type) => /mpegurl|hvc1/.test(type) ? 'probably' : ''
    Object.defineProperties(media, {
      src: { set() { state.loads++ } },
      readyState: { get: () => state.ready },
      paused: { get: () => state.paused },
      ended: { get: () => state.ended },
      error: { get: () => state.error },
      currentTime: { get: () => state.time, set(time) { events.push(time); state.time = time } },
      buffered: { get: () => ({ length: 2, start: (i) => [0, 19][i], end: (i) => [12, 24][i] }) },
      webkitCurrentPlaybackTargetIsWireless: { get: () => state.wireless },
      webkitDisplayingFullscreen: { get: () => state.fullscreen },
    })
    media.webkitExitFullscreen = () => { state.fullscreen = false }
    media.load = () => Object.assign(state, { paused: true, ready: 0, time: 0, error: null, ended: false })
    media.play = async () => {
      events.push('play')
      state.paused = false
      fire('playing')
    }
    media.pause = () => { state.paused = true }
  })
  const first = 'e0000000000000000000000000000001'
  const next = 'e0000000000000000000000000000002'
  const leases = []
  const places = []
  await page.route('**/api/watch/leases', async (route) => {
    leases.push(route.request().postDataJSON())
    const response = await route.fetch()
    const lease = await response.json()
    if (lease.itemId === first) {
      lease.resumeMs = 9000
      lease.nextEpisode = { itemId: next, title: 'Second', seasonNumber: 1, episodeNumber: 2 }
    }
    await route.fulfill({ response, json: lease })
  })
  page.on('request', (request) => {
    if (request.url().endsWith('/api/watch/progress')) places.push(request.postDataJSON().positionMs)
  })
  const loaded = (number) => page.waitForFunction((count) => window.native.loads === count, number)
  const metadata = () => page.evaluate(() => window.native.metadata())
  const log = () => page.evaluate(() => window.native.events)
  await page.goto(`${origin}/app/watch/${first}`)
  await loaded(1)
  check('waits for metadata', (await log()).length === 0)
  await metadata()
  await page.evaluate(() => {
    window.native.wireless = true
    document.querySelector('video').dispatchEvent(new Event('webkitcurrentplaybacktargetiswirelesschanged'))
  })
  await page.waitForTimeout(1600)
  check('seeks before play and leaves a stationary AirPlay clock alone', (await log()).join() === 'metadata,9,play', await log())
  check('only paints the current buffered range', await page.locator('.scrub .track').evaluate((bar) => bar.style.getPropertyValue('--buffered') === '50%'))
  await page.evaluate(() => navigator.serviceWorker.dispatchEvent(new MessageEvent('message', {
    data: { open: '/app/title/movie/9001' },
  })))
  const alert = page.locator('.toast', { hasText: 'Ready to watch' })
  await alert.getByRole('button', { name: 'Open' }).waitFor()
  check('an alert waits for a tap before leaving the film', page.url().endsWith(first) && await log().then((events) => events.at(-1) === 'play'))
  await page.evaluate(() => {
    const video = document.querySelector('video')
    window.native.wireless = false
    video.currentTime = 0
    video.dispatchEvent(new Event('seeked'))
  })
  await panel(page, 'Quality')
  await choose(page, 'Best')
  await loaded(2)
  await metadata()
  check('rewinding to zero survives a quality change', places.includes(0) && (await log()).slice(-3).join() === 'metadata,0,play', places)
  await page.evaluate(() => {
    window.native.error = { code: MediaError.MEDIA_ERR_DECODE }
    document.querySelector('video').dispatchEvent(new Event('error'))
  })
  await loaded(3)
  check('a decode error retries without HEVC', leases[1].hevc === true && leases[2].hevc === false)
  await metadata()
  await page.evaluate(() => {
    window.originalVideo = document.querySelector('video')
    Object.assign(window.native, { ended: true, paused: true, fullscreen: true, time: 24 })
    window.originalVideo.dispatchEvent(new Event('ended'))
  })
  check('the next episode is visible outside native fullscreen', await page.evaluate(() => !window.native.fullscreen))
  check('offers replay as well as the next episode', await page.getByRole('button', { name: 'Play again' }).isVisible())
  const firstRefresh = page.waitForRequest('**/api/home')
  await page.getByRole('button', { name: 'Play next' }).click()
  await loaded(4)
  await firstRefresh
  check('leaves native fullscreen and reuses the video for the next episode', leases[3].itemId === next && await page.evaluate(() =>
    window.originalVideo === document.querySelector('video') && !window.native.fullscreen))
  // Hold the stop beyond both former polling delays. Home must only read
  // the new position once the release has reached the server.
  const stop = Promise.withResolvers()
  const stopping = page.waitForRequest('**/api/watch/stop')
  await page.route('**/api/watch/stop', async (route) => {
    await stop.promise
    await route.continue()
  })
  let reads = 0
  page.on('request', (request) => { if (request.url().endsWith('/api/home')) reads++ })
  const refresh = page.waitForRequest('**/api/home')
  try {
    await press(page, 'Back')
    await stopping
    await page.waitForFunction(() => !document.querySelector('.app-shell').inert)
    await page.waitForTimeout(2700)
    check('the page waits for the outstanding stop', reads === 0, reads)
  } finally {
    stop.resolve()
  }
  await refresh
  check('the settled stop refreshes Home once', reads === 1, reads)
  const before = await log()
  await metadata()
  check('late metadata cannot restart a closed player', (await log()).length === before.length + 1)
  check('no native player errors', problems.length === 0, problems)
}
