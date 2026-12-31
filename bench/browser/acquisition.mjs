/** A real request, worker, importer, viewer index and player. Only upstream services are simulated. */
import fs from 'node:fs/promises'
import http from 'node:http'
import path from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { startMediaServer } from '../lib/media-server.mjs'
import { ROOT, startStrimi } from '../lib/strimi.mjs'
import { ITEMS } from '../lib/world.mjs'
import { press } from './one-thing.mjs'

// Run the same two browser journeys when invoked directly.
if (process.argv[1] === import.meta.filename) {
  process.argv.push('--only', 'acquisition')
  void import('./run.mjs')
}

export async function nativeAcquisition({ page, context, engine, check, shot }) {
  const dir = await fs.mkdtemp(path.join(ROOT, 'bench/out/acquire-'))
  const media = await startMediaServer()
  const roots = { movies_dir: path.join(dir, 'movies'), tv_dir: path.join(dir, 'tv'), staging_dir: path.join(dir, 'stage') }
  const done = path.join(dir, 'done')
  const storage = path.join(done, 'River.2020.1080p.WEB-DL.mkv')
  const movie = { id: 8002, title: 'River', release_date: '2020-01-01', media_type: 'movie' }
  const row = (id, Name) => ({ ...ITEMS[0], Name, Id: String(id).padStart(32, '0'), ProviderIds: { Tmdb: String(id) }, ImageTags: {}, BackdropImageTags: [] })
  const show = { ...row(1429, 'Attack on Titan'), Type: 'Series' }
  const second = { ...show, Id: row(90002).Id }
  media.addItems(show, second,
    { ...row(90001, 'First episode'), Type: 'Episode', SeriesId: show.Id, ParentIndexNumber: 1, IndexNumber: 1 },
    { ...row(90003, 'Second episode'), Type: 'Episode', SeriesId: second.Id, ParentIndexNumber: 2, IndexNumber: 1 },
    { ...row(90004, 'Season 1'), Type: 'Season', SeriesId: show.Id, IndexNumber: 1 },
    { ...row(90005, 'Season 2'), Type: 'Season', SeriesId: second.Id, IndexNumber: 2 },
    row(557, 'Spider-Man'), row(11, "Ocean's Eleven"))
  const state = { available: false, percent: 25, complete: false, submissions: 0 }
  const scored = ['Upstream', 'Downstream']
  const pages = []
  let rated = 0
  const service = http.createServer(async (req, res) => {
    const { pathname, searchParams: q } = new URL(req.url, 'http://fixture')
    const json = (value) => res.end(JSON.stringify(value))
    const unavailable = () => { res.statusCode = 503; res.end('private-fixture-value') }
    if (pathname === '/discover/movie') {
      const number = Number(q.get('page'))
      pages.push(number)
      return json({ total_pages: 2, results: [{ ...movie, id: 8100 + number, title: scored[number - 1] }] })
    }
    if (pathname === '/internal/ratings/batch') {
      // Each page asks separately. Page one can be complete while page two is pending.
      const { items } = JSON.parse(Buffer.concat(await req.toArray()).toString())
      const ratings = Object.fromEntries(items
        .filter(({ mediaType, id }) => mediaType === 'movie' && id >= 8101 && id < 8101 + rated)
        .map(({ id }) => ['movie:' + id, { metacritic: 90, rottenTomatoes: 90 }]))
      return json({ complete: Object.keys(ratings).length === items.length, ratings })
    }
    if (state.badRow && ['/trending/all/week', '/search/multi'].includes(pathname)) {
      return json({ results: [{ ...movie, id: 'unreadable' }] })
    }
    if (pathname === '/trending/all/week' && state.unreadable) {
      res.setHeader('Content-Type', 'text/html')
      return res.end('<html>Unavailable</html>')
    }
    if (pathname === '/search/multi') {
      if (state.outage) return unavailable()
      return json({ results: q.get('query') === movie.title ? [movie] : [] })
    }
    if (pathname === '/movie/8002') return json(movie)
    if (pathname === '/movie/8005') return json({ ...movie, id: 8005, title: 'Downstream' })
    if (pathname === '/movie/8004') return json({ ...movie, id: 8004 })
    if (pathname === '/movie/8003') return unavailable()
    if (pathname === '/tv/1429') return json({ id: 1429, name: 'Attack on Titan',
      seasons: [1, 2].map(n => ({ season_number: n, name: 'Season ' + n, episode_count: 1, air_date: '2020-01-01' })),
      alternative_titles: { results: [{ title: 'Shingeki no Kyojin' }] } })
    if (pathname === '/torrent') {
      if (q.get('t') === 'caps') return res.end('<caps><searching><movie-search available="yes" supportedParams="q,tmdbid"/></searching></caps>')
      const item = q.get('tmdbid') === '8004' ? `<item><title>River.2020.1080p.WEB-DL.x264</title><guid>backup</guid>
        <enclosure url="magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567" length="1073741824"/>
        <attr name="seeders" value="7"/></item>` : ''
      return res.end(`<rss><channel>${item}</channel></rss>`)
    }
    if (pathname === '/feed') {
      if (q.get('t') === 'caps') return res.end('<caps><searching><movie-search available="yes" supportedParams="q,tmdbid"/></searching></caps>')
      if (state.feedDown) return unavailable()
      const guid = state.cancelled && q.get('q') === 'River 2020' ? 'replacement' : 'film'
      if (guid === 'replacement') state.researched = true
      const item = state.available ? `<item><title>River.2020.1080p.WEB-DL.x264</title><guid>${guid}</guid><enclosure url="${origin}/${guid}" length="1073741824"/></item>` : ''
      return res.end(`<rss><channel>${item}</channel></rss>`)
    }
    if (pathname === '/api') {
      if (q.get('name') === 'delete') {
        if (q.get('mode') === 'queue' && q.get('value') === 'film') state.cancelled = true
        state.name = undefined
        return json({ status: true })
      }
      if (q.get('mode') === 'addurl') {
        state.submissions++
        state.name = q.get('nzbname')
        state.job = state.cancelled ? 'replacement' : 'film'
        return json({ status: true, nzo_ids: [state.job] })
      }
      if (q.get('mode') === 'queue' || q.get('mode') === 'history') {
        if (state.sabDown) return unavailable()
        const mode = q.get('mode')
        const slots = []
        if (state.name && state.complete === (mode === 'history')) {
          slots.push(state.complete ? { nzo_id: state.job, name: state.name, storage, status: 'Completed' }
            : { nzo_id: state.job, filename: state.name, status: 'Downloading', percentage: String(state.percent) })
        }
        return json({ [mode]: { noofslots: slots.length, slots } })
      }
      return json({ status: true })
    }
    if (pathname === '/torrents/mylist') return state.sabDown ? unavailable() : json({ success: true, data: [] })
    if (pathname === '/torrents/checkcached') { res.statusCode = 502; return res.end('private-fixture-value') }
    if (pathname === '/torrents/createtorrent') return json({ success: true, data: { torrent_id: 7 } })
    return json({ results: [] })
  })
  await new Promise((done) => service.listen(0, '127.0.0.1', done))
  const origin = 'http://127.0.0.1:' + service.address().port
  let server, db
  try {
    await fs.mkdir(done)
    server = await startStrimi({ mediaOrigin: media.origin, dataDir: dir, more: {
      STRIMI_TMDB_URL: origin, STRIMI_TMDB_API_KEY: 'private-fixture-value', STRIMI_CATALOG_PREFER_TMDB: '1',
      STRIMI_ADMIN_SECRET: 'bench-admin',
      STRIMI_RATINGS_BRIDGE_URL: origin, STRIMI_BRIDGE_SECRET: 'private-fixture-value',
      STRIMI_ACQUIRE_CONFIG_JSON: JSON.stringify({
        roots, feeds: [
          { id: 'test', name: 'Test', protocol: 'newznab', url: origin + '/feed' },
          { id: 'backup', name: 'Backup', protocol: 'torznab', url: origin + '/torrent' },
        ],
        sabnzbd: { url: origin, api_key: 'test', complete_dir: done, min_free_gib: 0 },
        debrid: { provider: 'torbox', url: origin, api_key: 'test', download_dir: path.join(dir, 'cloud') },
      }),
    } })
    const health = await fetch(server.origin + '/healthz')
    check('native worker is alive at startup', health.ok && (await health.json()).ok)
    db = new DatabaseSync(path.join(dir, 'data/acquire.db'), { timeout: 5000 })
    const admin = async (action) => {
      const res = await fetch(server.origin + '/api/admin/acquire/' + action, {
        method: action === 'tick' ? 'POST' : 'GET', headers: { 'X-Strimi-Admin-Secret': 'bench-admin' },
      })
      if (!res.ok) throw Error(action + ' failed ' + res.status)
      return res.json()
    }
    const tick = () => admin('tick')
    const status = () => admin('status')
    const button = (name) => page.getByRole('button', { name, exact: true })
    const [name, value] = (await server.signIn('Test Native', 'jf-native')).split('=')
    await context.addCookies([{ name, value, url: server.origin, httpOnly: true }])
    await page.goto(server.origin + '/app/library')
    const library = page.getByLabel('Find in the library')
    const keyboard = async (field) => check('phone search keyboard preferences', await field.evaluate((el) =>
      el.getAttribute('autocorrect') === 'off' && el.getAttribute('autocapitalize') === 'off' && !el.spellcheck))
    await keyboard(library)
    for (const [query, title] of [['AOT', 'Attack on Titan'], ['shingeki', 'Attack on Titan'], ['spiderman', 'Spider-Man'], ['ocean’s', "Ocean's Eleven"]]) {
      await library.fill(query)
      check('Library finds ' + query, await page.locator('.grid .name').allTextContents().then(names => names.length === 1 && names[0] === title))
    }
    await library.fill('Attack on Titan')
    const card = page.locator('.title-card').filter({ hasText: 'Attack on Titan' })
    check('one Library card for two visible folders', await card.count() === 1)
    await shot('library-grouped')
    await card.tap()
    await page.getByRole('button', { name: 'Season 1', exact: true }).tap()
    await page.getByRole('button', { name: 'Watch episode 1, First episode' }).waitFor()
    await page.getByRole('button', { name: 'Season 2', exact: true }).tap()
    await page.getByRole('button', { name: 'Watch episode 1, Second episode' }).waitFor()
    await shot('library-second-folder')
    await page.goto(server.origin + '/app/library')
    await library.fill('x'.repeat(100))
    await shot('library-long-search')
    check('a long query stays inside the grid', await page.locator('.grid > button.nothing').evaluate(el =>
      el.offsetHeight >= 44 && el.scrollWidth <= el.clientWidth && el.getBoundingClientRect().right <= innerWidth))
    await library.fill(movie.title)
    await shot('library-search-all')
    await button('Search all of Strimi for "River"').tap()
    const browse = page.getByLabel('Search films and shows')
    await keyboard(browse)
    check('Browse keeps the query', new URL(page.url()).pathname === '/app/browse' && await browse.inputValue() === 'River')
    await page.locator('.title-card').filter({ hasText: 'River' }).tap()
    await button('Add to Strimi').tap()
    await page.getByText('Looking for it', { exact: true }).waitFor()
    check('the request is searching', (await status()).activeTitles === 1)
    state.available = true
    db.exec("UPDATE acquire_titles SET next_check_at=0,next_search=0 WHERE tmdb_id=8002")
    await tick()
    await tick()
    await page.reload()
    await page.getByText('Downloading', { exact: true }).waitFor()
    check('the worker submitted one transfer', state.submissions === 1)
    await page.goto(server.origin + '/app/title/movie/8005')
    await button('Add to Strimi').tap()
    await page.getByText('Waiting in queue', { exact: true }).waitFor()
    db.exec("UPDATE acquire_titles SET created_at=1 WHERE tmdb_id=8005")
    const requests = new DatabaseSync(path.join(dir, 'data/strimi.db'), { timeout: 5000 })
    try {
      requests.exec("UPDATE external_requesters SET added_at=1 WHERE tmdb_id=8005")
    } finally {
      requests.close()
    }
    await tick()
    await page.reload()
    await page.getByText('Waiting in queue', { exact: true }).waitFor()
    check('a queued film has no false miss or retry', !await page.getByText('Not found yet').count() && !await button('Check again').count())
    await shot('acquisition-queued')
    await button('Cancel request').tap()
    await button('Add to Strimi').waitFor()
    await page.waitForLoadState('networkidle')
    db.exec("UPDATE acquire_transfers SET last_progress_at=1 WHERE remote_id='film'")
    await tick()
    await page.goto(server.origin + '/app/title/movie/8002')
    await page.getByText('Taking longer than usual').waitFor()
    await shot('acquisition-stuck')
    // One transfer resumes. The other stays frozen until it is replaced.
    const frozen = engine === 'chromium'
    if (!frozen) state.percent = 60
    await button('Check again').tap()
    await page.getByText('Looking for it again').waitFor()
    await tick()
    await page.reload()
    await page.getByText('Downloading', { exact: true }).waitFor()
    if (frozen) {
      check('Check again replaced the frozen transfer using the text fallback',
        state.cancelled && state.researched && state.job === 'replacement' && state.submissions === 2)
    } else {
      check('Check again polled the original transfer', (await status()).transfers[0].percent === 60 && state.submissions === 1)
    }
    await fs.copyFile(path.join(ROOT, 'crates/strimi-acquire/tests/data/video.mkv'), storage)
    state.complete = true
    for (let i = 0; i < 10 && (await status()).transfers[0]?.status !== 'verifying'; i++) await tick()
    const files = await fs.readdir(roots.movies_dir, { recursive: true })
    const installed = path.join(roots.movies_dir, files.find(file => file.endsWith('.mkv')))
    check('the importer published the fixture', (await fs.stat(storage)).ino === (await fs.stat(installed)).ino)
    await page.reload()
    await page.getByText('Adding to the library').waitFor()
    media.addItems({ ...row(8002, 'River'), Path: installed })
    check('the index confirmed the import', (await tick()).imported === 1 && (await status()).activeTransfers === 0)
    await page.reload()
    await button('Watch').tap()
    await page.waitForFunction(() => document.querySelector('video')?.currentTime > 0.5)
    check('the imported film plays', media.playsOf('jf-native').length > 0)
    // Closing playback refreshes the title, diary and activity in the background.
    // Let those reads finish before navigating away from this document.
    const activity = page.waitForResponse(server.origin + '/api/activity')
    await press(page, 'Back')
    await page.waitForFunction(() => !document.querySelector('.app-shell').inert)
    await activity
    await page.waitForLoadState('networkidle')
    await page.goto(server.origin + '/app/browse?type=movie')
    const scores = page.getByRole('status').filter({ hasText: 'Some scores are unavailable.' })
    const cards = page.locator('.grid .title-card .name')
    await cards.nth(1).waitFor()
    pages.length = 0
    await page.getByText('Scored 70+', { exact: true }).tap()
    await scores.waitFor()
    await shot('browse-scores-unavailable')
    check('an incomplete first page offers retry without a false miss or automatic advance',
      await button('Try again').isVisible() && !await button('Show more').count() &&
      !await page.getByText('Nothing fits that.').count() && pages.join() === '1', pages)
    rated = 1
    await button('Try again').tap()
    await cards.first().waitFor()
    await shot('browse-scores-partial')
    check('the first card stays visible when the next page needs retry',
      (await cards.allTextContents()).join() === scored[0] && await scores.isVisible() &&
      !await button('Show more').count() && pages.join() === '1,1,2', pages)
    rated = 2
    await button('Try again').tap()
    await cards.nth(1).waitFor()
    check('retry reads only the unconsumed page and clears the warning',
      pages.join() === '1,1,2,2' && (await cards.allTextContents()).join() === scored.join() &&
      !await scores.count() && !await button('Try again').count(), pages)
    await shot('browse-scores-recovered')
    state.unreadable = true
    await page.goto(server.origin + '/app/browse')
    await page.getByText(/could not load/).waitFor()
    check('unreadable catalog never looks empty', !await page.getByText('Nothing fits that.').count())
    await shot('browse-unreadable')
    state.badRow = true
    await page.reload()
    await page.getByText(/could not load/).waitFor()
    check('a malformed title offers a retry on Browse', await button('Try again').isVisible())
    await shot('browse-malformed-title')
    const warning = page.getByText('Catalog search is temporarily unavailable. Try again in a moment.')
    await browse.fill('Unlisted title')
    await warning.waitFor()
    check('malformed titles cannot produce a false miss', !await page.getByText(/Nothing is called/).count())
    await shot('browse-malformed-empty')
    await browse.fill('Attack on Titan')
    await card.waitFor()
    check('malformed titles preserve local results and warn', await card.count() === 1 && await warning.isVisible())
    await shot('browse-malformed-local')
    state.badRow = false
    await browse.fill('Unlisted title')
    await page.getByText(/Nothing is called/).waitFor()
    check('a healthy miss has no warning', !await warning.count())
    // This query has a cached degraded answer. Check the fresh answer too.
    const healthy = page.waitForResponse(response => {
      const url = new URL(response.url())
      return url.pathname === '/api/catalog/search' && url.searchParams.get('q') === 'Attack on Titan'
    })
    await browse.fill('Attack on Titan')
    const answer = await (await healthy).json()
    await card.waitFor()
    await warning.waitFor({ state: 'hidden' })
    check('a healthy local match has no warning', answer.degraded === false && !await warning.count())
    state.outage = true
    await browse.fill('Unlisted title')
    await page.getByText('Catalog search is temporarily unavailable. Try again in a moment.').waitFor()
    check('an outage is distinct from no matches', !await page.getByText(/Nothing is called/).count())
    await shot('browse-outage')
    await browse.fill('Attack on Titan')
    await card.waitFor()
    await warning.waitFor()
    check('partial outage keeps one matching local card and a warning', await card.count() === 1 && await warning.isVisible())
    await shot('browse-partial-outage')
    await card.tap()
    await page.getByRole('button', { name: 'Season 2', exact: true }).waitFor()
    if (engine === 'chromium') await faults({ state, db, media, server, check, tick, status })
  } finally {
    db?.close()
    await server?.stop()
    await media.close()
    service.closeAllConnections()
    await new Promise((done) => service.close(done))
    await fs.rm(dir, { recursive: true, force: true })
  }
}

async function faults({ state, db, media, server, check, tick, status }) {
  // Two parked jobs stay parked across the deliberately idle second observation.
  state.sabDown = state.feedDown = media.settings.sessionsDown = true
  db.exec(`
    INSERT INTO acquire_transfers(media_type,tmdb_id,season_number,release_guid,release_title,feed_id,backend,remote_id,status,created_at,updated_at,episodes)
    VALUES ('movie',21,0,'a','Test','test','sabnzbd','owned','stalled',1,1,'[]'),
           ('movie',22,0,'b','Test','test','torbox','1','mismatch',1,1,'[]');
    INSERT INTO acquire_meta VALUES ('usenet_failed:8004:0:0',unixepoch(),unixepoch());
    INSERT INTO acquire_titles(media_type,tmdb_id,title,quality_profile,status,requested_by,created_at,updated_at)
    VALUES ('movie',8003,'Test','default','pending','test',1,1),
           ('movie',8004,'Test','default','pending','test',1,1);
  `)
  await tick()
  const failed = await status()
  const log = server.errors.join('')
  for (const service of ['SABnzbd', 'TorBox answered with status 503', 'TorBox answered with status 502', 'Jellyfin', 'catalog', 'feed']) {
    check(service + ' failure in stderr and admin status', log.split('\n').some(line => line.startsWith('acquisition error:') && line.includes(service))
      && failed.lastTick.lastErrors.some(message => message.includes(service)), failed.lastTick.lastErrors)
  }
  check('no service body or key was logged', !log.includes('private-fixture-value') && !JSON.stringify(failed).includes('private-fixture-value'))
  db.exec("UPDATE acquire_transfers SET retry_at=9223372036854775807 WHERE status IN ('mismatch','stalled')")
  state.sabDown = media.settings.sessionsDown = false
  await tick()
  const idle = await status()
  check('an idle tick cannot hide a stalled or mismatched transfer', idle.stalledJobs === 2 && !idle.ok && idle.consecutiveFailures > 1 &&
    idle.lastSuccessAt === failed.lastSuccessAt && idle.lastTick.errors === 0 && idle.lastTick.lastErrors.length > 0)
}
