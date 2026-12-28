/** What happens when segments are slow, and when a stream is ended from elsewhere. */

const segmentsOf = (media, since) => media.requests.filter((request) => request.raw.includes('/hls1/') && request.at > since)

/** Whether anything in the middle shows through what is drawn over it. */
const buttonsBehind = (page) => page.evaluate(() => [...document.querySelectorAll('.chrome-middle button, .skip')]
  .filter((button) => button.checkVisibility({ visibilityProperty: true })).map((button) => button.getAttribute('aria-label') ?? button.textContent))

const playFirst = async (page, origin, whileLoading) => {
  await page.goto(`${origin}/app`)
  await page.locator('.hero .button').click()
  await whileLoading?.()
  await page.waitForFunction(() => document.querySelector('video').currentTime > 0.5)
}

/** Segments that take almost as long as they last. Auto has to step down. */
export async function recovery({ page, origin, check, measured, engine, round }) {
  const leases = []
  page.on('response', async (response) => {
    if (response.url().endsWith('/api/watch/leases')) leases.push({ at: performance.now(), body: await response.json() })
  })
  await playFirst(page, origin)
  const started = performance.now()
  const source = await page.evaluate(() => document.querySelector('video').currentSrc)
  check('starts at the desktop cap', leases[0]?.body.maxBitrate === 10_000_000, leases[0]?.body.maxBitrate)
  await page.waitForFunction((before) => document.querySelector('video').currentSrc !== before, source, { timeout: 30_000 })
  // The page can use an answer before this has read its copy of it.
  while (leases.length < 2) await page.waitForTimeout(20)
  const [first, second] = leases
  check('steps down to what the network carries', second.body.maxBitrate < first.body.maxBitrate, second.body.maxBitrate)
  check('moves the same lease on by one generation', second.body.leaseId === first.body.leaseId && second.body.generation === 2)
  check('leaves the start alone for twelve seconds', second.at - first.at >= 11_500, second.at - first.at)
  // A slow download goes straight to what fits, a stall only one step down. Either way the picture has to follow.
  const width = second.body.maxBitrate < 1_500_000 ? 320 : 640
  await page.waitForFunction((expected) => document.querySelector('video').videoWidth === expected, width)
  check('and the picture is the one for that quality', true)
  // The new stream has a size before it has been placed, so wait for it to play.
  await page.waitForFunction(() => document.querySelector('video').currentTime > 0.1 && !document.querySelector('.spinner'))
  const at = await page.evaluate(() => document.querySelector('video').currentTime)
  check('carries on from the same place', at > 6, at)
  check('does not keep changing', leases.length <= 3, leases.length)
  measured[`${engine}StepDownS`] = round((performance.now() - started) / 1000)
}

/** Ended from another device while segments are still being fetched. */
export async function revocation({ page, origin, check, measured, engine, media, signIn, round, shot }) {
  const urls = []
  page.on('request', (request) => request.url().includes('/segment.') && urls.push(request.url()))
  let lease
  page.on('response', async (response) => {
    if (response.url().endsWith('/api/watch/leases')) lease = await response.json()
  })
  await playFirst(page, origin, async () => {
    await page.locator('.chrome').waitFor()
    await page.locator('.spinner').waitFor()
    const behind = await buttonsBehind(page)
    check('no buttons show behind the spinner', behind.length === 0, behind)
    await shot('dark-player-spinner')
  })
  await page.locator('.spinner').waitFor({ state: 'detached' })
  check('the buttons are back once it plays', (await buttonsBehind(page)).includes('Pause'), await buttonsBehind(page))
  const other = await signIn()
  const ended = await fetch(`${origin}/api/watch/leases/${lease.leaseId}/revoke`, { method: 'POST', headers: { Cookie: other } })
  const at = performance.now()
  check('another device can end it', ended.status === 204, ended.status)
  const refused = await Promise.all(urls.map(async (url) => (await fetch(url)).status))
  check('every segment address is refused at once', refused.length > 0 && refused.every((status) => status === 403), refused)
  await page.locator('.notice p').waitFor({ timeout: 8_000 })
  measured[`${engine}RevocationNoticeS`] = round((performance.now() - at) / 1000)
  const text = await page.locator('.notice p').textContent()
  check('the player says so', text === 'This was stopped, or signed out somewhere else.', text)
  const behind = await buttonsBehind(page)
  check('no buttons show behind the notice', behind.length === 0, behind)
  await shot('dark-player-notice')
  check('no later segment reached the media server', segmentsOf(media, at).filter((request) => request.url.searchParams.get('PlaySessionId') === playOf(media, lease)).length === 0)
  await page.getByRole('button', { name: 'Play again' }).click()
  await page.waitForFunction(() => document.querySelector('video').currentTime > 0.2 && !document.querySelector('video').paused)
  check('playing again opens a new stream', true)

  await fetch(`${origin}/api/session/everywhere`, { method: 'POST', headers: { Cookie: other } })
  await page.locator('.notice p', { hasText: 'Sign in to watch this.' }).waitFor({ timeout: 8_000 })
  check('signing out everywhere asks this player to sign in', await page.evaluate(() => !document.querySelector('video').hasAttribute('src')))
}

/** The play session behind a lease, read from what the media server was asked. */
function playOf(media, lease) {
  const master = media.requests.find((request) => request.url.searchParams.get('DeviceId') === `strimi-${lease.leaseId}`)
  return master?.url.searchParams.get('PlaySessionId')
}
