import { openPage, openSettings, openTitle, tooLow } from './walk.mjs'
import { choose, panel, press, until } from './one-thing.mjs'

const episode = (number) => 'e' + String(number).padStart(31, '0')
const seriesId = 'a' + '1'.padStart(31, '0')
const show = '/app/title/tv/9101'
const button = (page, name) => page.getByRole('button', { name, exact: true })
const jump = (page, time) => page.evaluate((to) => { document.querySelector('video').currentTime = to }, time)
const playing = (page, number) => page.waitForFunction((id) => {
  const video = document.querySelector('video')
  return location.pathname.endsWith(id) && !video.paused && video.currentTime > 0 && video.currentTime < 6
}, episode(number))
const change = (page, path, apply) => page.route('**/api/' + path, async (route) => {
  const response = await route.fetch()
  const json = await response.json()
  apply(json)
  await route.fulfill({ response, json })
})
const ready = (number) => ({
  itemId: episode(number), seriesId, seasonNumber: 1, episodeNumber: number, title: 'Dead Reckoning',
  stillUrl: `/api/library/image/${episode(number)}?kind=Primary&w=320`,
})

/** Real media, with the successor and marker cases supplied by the fixture. */
export async function upNext({ page, origin, check, shot, problems }) {
  const requests = []
  const still = ready(3).stillUrl
  page.on('request', (request) => {
    const path = new URL(request.url()).pathname
    if (path.startsWith('/api/watch/')) requests.push({ path, ...request.postDataJSON() })
  })
  await change(page, 'watch/leases', (lease) => {
    lease.nextEpisode = ready(Number(lease.itemId.slice(1)) + 1)
    lease.nextEpisodeGap = lease.finale = null
    lease.segments = [{ kind: 'outro', startMs: 20_000, endMs: 24_000 }]
  })
  await page.goto(origin + show)
  await page.locator('.episode').nth(1).click()
  await playing(page, 2)
  const leases = () => requests.filter((one) => one.path.endsWith('/leases'))
  const supported = await page.evaluate(() => {
    window.originalVideo = document.querySelector('video')
    return document.fullscreenEnabled
  })
  const image = page.waitForRequest((request) => request.url().endsWith(still))
  await jump(page, 6)
  await image
  check('only the still is warmed before credits', leases().length === 1 && !await page.locator('.up-next').count())
  await jump(page, 20.1)
  await page.getByText('Next in 8s').waitFor()
  await press(page, 'Pause')
  const card = page.locator('.up-next')
  const saved = await card.innerText()
  await shot('dark-up-next')
  await page.waitForTimeout(1100)
  check('pause holds an eight second offer and hides Skip credits', await card.innerText() === saved && !await page.locator('.skip').count())
  check('the card clears controls and has full size buttons', (await tooLow(page, '.up-next')).length === 0 &&
    await card.evaluate((box) => box.getBoundingClientRect().bottom < document.querySelector('.chrome-bottom').getBoundingClientRect().top))
  await button(page, 'Watch credits').click()
  await button(page, 'Next: S1 E3').waitFor()
  await jump(page, 15)
  await page.locator('.next-pill').waitFor({ state: 'detached' })
  await jump(page, 20.2)
  await card.waitFor()
  await page.keyboard.press('Escape')
  await button(page, 'Next: S1 E3').waitFor()
  if (supported) {
    await press(page, 'Full screen')
    await page.waitForFunction(() => document.fullscreenElement)
  }

  check('dismissal and rewind open no lease', leases().length === 1)
  await page.evaluate(() => {
    const video = window.originalVideo
    const play = video.play.bind(video)
    video.play = () => {
      video.play = play
      return Promise.reject(new DOMException('A touch is needed', 'NotAllowedError'))
    }
  })
  await button(page, 'Next: S1 E3').click()
  await button(page, 'Tap to play S1 E3').click()
  await playing(page, 3)
  const stop = requests.findIndex((one) => one.path.endsWith('/stop'))
  const watched = requests[stop - 1]
  check('early handoff saves the full duration before stop and opens one successor', leases().length === 2 &&
    watched.positionMs === 24_000 && watched.paused === false && stop < requests.indexOf(leases()[1]))
  check('one video and the same full screen survive a refused play and a tap', await page.evaluate((full) =>
    document.querySelector('video') === window.originalVideo && (!full || document.fullscreenElement === document.querySelector('.theatre')), supported))
  await page.evaluate(() => history.back())
  await page.waitForFunction(() => !document.querySelector('.app-shell').inert)
  check('one Back returns to the show', page.url() === origin + show)
  check('no errors during the switch', problems.length === 0, problems)
}

/** Run real timers and actual ended events. Seeking the fixture clock simulates untouched playback. */
export async function handsFree({ page, check, origin, shot }) {
  const opened = []
  await change(page, 'watch/leases', (lease) => {
    opened.push(lease.itemId)
    const number = Number(lease.itemId.slice(1))
    lease.nextEpisode = ready(number + 1)
    lease.nextEpisodeGap = lease.finale = null
    lease.segments = number === 1 ? [{ kind: 'outro', startMs: 4000, endMs: 9000 }] : []
  })
  await page.goto(origin + show)
  await page.locator('.episode').first().click()
  await playing(page, 1)
  await jump(page, 4.1)
  await button(page, 'Skip credits').click()
  await page.waitForFunction(() => document.querySelector('video').currentTime >= 9)
  check('a fifteen second tail keeps the scene and offers no countdown', !await page.locator('.up-next').count())
  for (let number = 1; number <= 4; number++) {
    await jump(page, 22.8)
    await page.waitForFunction(() => document.querySelector('video').currentTime > 22.7)
    check(`episode ${number} never cuts dialogue`, !await page.locator('.up-next').count())
    if (number === 4) break
    await page.getByText('Next in 6s').waitFor()
    await playing(page, number + 1)
  }
  await page.getByText('Still watching?', { exact: true }).waitFor()
  await shot('dark-binge-guard')
  check('after three automatic advances the fourth episode stops', opened.join() === [1, 2, 3, 4].map(episode).join()
    && await page.evaluate(() => document.querySelector('video').ended))
  await button(page, 'Done for now').click()
  await page.waitForFunction(() => !document.querySelector('.app-shell').inert)
  check('one Back exits the entire run', page.url() === origin + show)
}

export async function missingEpisode(run) {
  const { page, check, origin, shot } = run
  const title = 'Avatar: Seven Havens'
  const gap = { seasonNumber: 1, episodeNumber: 3, phase: 'acquiring', title: 'The Order', tmdbId: 9101, seriesId }
  const opened = []
  await change(page, 'home', (home) => {
    const hero = home.hero.find((item) => item.itemId === seriesId)
    home.hero = [{ ...hero, title }]
    home.nextUp = [{ itemId: episode(4), mediaType: 'tv', tmdbId: 9101, seriesId, title, label: 'S1 E4',
      imageUrl: hero.backdropUrl, gap, playable: false }]
  })
  await change(page, 'catalog/tv/9101', (hub) => {
    hub.title = title
    Object.assign(hub.library, { playableItemId: null, nextGap: gap })
  })
  await change(page, `library/shows/${seriesId}/seasons/1`, (answer) => {
    const [first, second, later] = answer.episodes
    answer.episodes = [first, second, { ...later, episodeNumber: 4, itemId: episode(4) }, { ...later, episodeNumber: 12 }]
    answer.missingEpisodes = [{ episodeNumber: 3, name: gap.title, phase: gap.phase }]
  })
  await change(page, 'watch/leases', (lease) => {
    opened.push(lease.itemId)
    lease.title = title + ', S1 E2'
    lease.nextEpisode = null
    lease.nextEpisodeGap = gap
    lease.finale = null
  })
  await page.goto(origin + '/app')
  const rail = page.locator('.going-play', { hasText: title })
  await rail.getByText('S1 E3 · Getting it').waitFor()
  check('the blocked card has no play icon or later episode label', !await rail.locator('.glyph').count() && !(await rail.innerText()).includes('E4'))
  await rail.scrollIntoViewIfNeeded()
  await shot('dark-gap-home')
  await button(page, 'See episodes').click()
  await page.getByText('Getting S1 E3').waitFor()
  await page.goBack()
  await rail.click()
  await page.locator('.episode-gap').waitFor()
  check('both entry points lead to a non-playable gap in order', !opened.length && !await page.locator('.title-do .main').count() &&
    await page.locator('.episodes li').evaluateAll((rows) => rows.map((row) => row.innerText.trim().split('.')[0]).join() === '1,2,3,4,12'
      && !rows[2].querySelector('button') && rows[2].innerText.includes('3. The Order · Getting it')))
  await page.locator('.episode-gap').scrollIntoViewIfNeeded()
  await shot('dark-gap-title')
  await page.locator('.episode').nth(1).click()
  await playing(page, 2)
  await jump(page, 23)
  await page.getByText('On its way, not ready yet').waitFor()
  await shot('dark-gap-player')
  check('the player ends on the missing third episode with no advance', opened.join() === episode(2) && !await button(page, 'Play next').count())
  await button(page, 'Back to show').click()
  await page.getByRole('button', { name: /Watch episode 4,/ }).click()
  await playing(page, 4)
  check('episode four remains an explicit choice', opened.join() === [2, 4].map(episode).join())
}

export async function autoplaySetting(run) {
  const { page, check, origin, shot } = run
  let saved
  page.on('request', (request) => {
    if (request.url().endsWith('/api/preferences') && request.method() === 'PUT') saved = request.postDataJSON()
  })
  await page.goto(origin + '/app')
  await openSettings(run)
  const toggle = page.getByRole('checkbox', { name: /Play next episode automatically/ })
  check('automatic playback starts enabled', await toggle.isChecked())
  await toggle.uncheck()
  const put = page.waitForResponse((response) => response.url().endsWith('/api/preferences') && response.request().method() === 'PUT')
  await choose(page, 'Bold')
  await put
  check('changing subtitles keeps automatic playback off', saved.autoPlayNext === false && saved.subtitles.weight === 'bold')
  check('the linked viewer keeps their language when automatic playback is switched off', await until(() => {
    const config = run.media.configurations.get(run.viewer)
    return config?.EnableNextEpisodeAutoPlay === false && config.AudioLanguagePreference === 'eng'
  }))
  await toggle.evaluate((control) => control.scrollIntoView({ block: 'center' }))
  await shot('dark-play-next-setting')
  const stored = (await run.api('GET', '/api/preferences')).body
  check('the server remembers both choices', stored.autoPlayNext === false && stored.subtitles.weight === 'bold')
  await openPage(run, 'Home')
  await openTitle(page, 'Night Ferry')
  await page.locator('.episode').first().click()
  await playing(page, 1)
  await jump(page, 20.1)
  await page.getByText('Next episode', { exact: true }).waitFor()
  check('Off still offers manual advance in the lower letterbox', await button(page, 'Play next').isVisible() &&
    await page.locator('.up-next').evaluate((card) => card.getBoundingClientRect().top >= (innerHeight + innerWidth * 9 / 16) / 2))
  await shot('dark-manual-next')
  await page.setViewportSize({ width: 844, height: 390 })
  await shot('dark-short-next')
  await button(page, 'Play next').click()
  await playing(page, 2)
  await panel(page, 'Subtitles and sound')
  check('the audio and subtitle controls remain available', await page.locator('.panel').isVisible())
}

/** A long terminal marker can hand off before the end. Carry deliberate track choices with it. */
export async function terminalCredits({ page, check, origin, shot }) {
  const progress = []
  page.on('request', (request) => {
    if (request.url().endsWith('/api/watch/progress')) progress.push(request.postDataJSON())
  })
  await change(page, 'watch/leases', (lease) => {
    lease.nextEpisode = lease.itemId === episode(1) ? ready(2) : null
    lease.nextEpisodeGap = null
    lease.finale = lease.nextEpisode ? null : {
      kind: 'season', completedSeason: 1, tmdbId: 9101, nextSeason: { seasonNumber: 2, phase: 'requestable' },
    }
    lease.segments = [{ kind: 'outro', startMs: 12_000, endMs: 24_000 }]
  })
  await page.goto(origin + show)
  await page.locator('.episode').first().click()
  await playing(page, 1)
  await page.waitForFunction(() => {
    const video = document.querySelector('video')
    return video.readyState >= 3 && !video.seeking && video.currentTime > 0.5
  })
  await panel(page, 'Subtitles and sound')
  await choose(page, 'English, Styled')
  await choose(page, 'Plain')
  await page.locator('input[name=audio-track]').last().check({ force: true })
  await page.waitForFunction(() => [...document.querySelectorAll('input[name=audio-track]')].at(-1)?.checked && !document.querySelector('video').paused)
  await press(page, 'Subtitles and sound')
  await jump(page, 12.2)
  await page.getByText('Next in 8s').waitFor()
  await button(page, 'Watch credits').focus()
  await page.waitForTimeout(1250)
  check('keyboard focus suspends countdown', await page.getByText('Next in 8s').isVisible())
  await page.locator('.theatre').focus()
  await playing(page, 2)
  check('the timer completed the outgoing episode', progress.some((place) => place.positionMs === 24_000 && !place.paused))
  await panel(page, 'Subtitles and sound')
  check('the new file keeps the sound, styled track and plain look', await page.locator('input[name=audio-track]').last().isChecked()
    && await page.getByRole('radio', { name: 'English, Styled' }).isChecked() && await page.getByRole('radio', { name: 'Plain' }).isChecked())
  await press(page, 'Subtitles and sound')
  await jump(page, 23)
  const requests = []
  await page.route('**/api/requests', (route) => {
    requests.push(route.request().postDataJSON())
    return route.fulfill({ json: {} })
  })
  await button(page, 'Get Season 2').waitFor()
  await shot('dark-season-complete')
  await button(page, 'Get Season 2').click()
  await page.getByText('Season 2 is on its way').waitFor()
  check('only the requested season is added', requests.length === 1 && requests[0].tmdbId === 9101 && requests[0].seasons.join() === '2')
}
