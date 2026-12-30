/** A private catalog, feed and queue for two friends using the real request worker. */
import fs from 'node:fs/promises'
import http from 'node:http'
import os from 'node:os'
import path from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { startStrimi } from './strimi.mjs'

export async function withRefill(mediaOrigin, run) {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'strimi-refill-'))
  const queue = new Set()
  const feed = { downloading: false, searches: [], queue }
  const service = http.createServer((req, res) => {
    const { pathname, searchParams: q } = new URL(req.url, 'http://fixture')
    const json = (value) => res.end(JSON.stringify(value))
    const id = Number(pathname.split('/').at(-1))
    if (pathname.startsWith('/movie/')) return json({ id, title: 'River ' + id, release_date: '2020-01-01' })
    if (pathname === '/tv/9101') return json({
      id, name: 'Night Ferry', first_air_date: '2020-01-01',
      seasons: [{ season_number: 1, episode_count: 8, air_date: '2020-01-01' }],
    })
    if (pathname === '/tv/9101/season/1') return json({
      episodes: Array.from({ length: 8 }, (_, i) => ({ id: i + 1, episode_number: i + 1, name: 'Part ' + (i + 1), air_date: '2020-01-01' })),
    })
    if (pathname === '/feed') {
      if (q.get('t') === 'caps') return res.end('<caps><searching><tv-search supportedParams="q,season,ep"/><movie-search supportedParams="q"/></searching></caps>')
      const ep = q.get('ep')
      if (ep) feed.searches.push(ep)
      const item = ep && feed.downloading
        ? `<item><title>Night.Ferry.S01E${ep.padStart(2, '0')}.1080p.WEB-DL.x264</title><guid>part${ep}</guid><enclosure url='${origin}/file/${ep}' length='1073741824'/></item>` : ''
      return res.end(`<rss><channel>${item}</channel></rss>`)
    }
    if (pathname === '/api') {
      if (q.get('name') === 'delete') queue.delete(q.get('value'))
      else if (q.get('mode') === 'addurl') {
        const ep = q.get('name').split('/').at(-1)
        queue.add(ep)
        return json({ status: true, nzo_ids: [ep] })
      } else if (q.get('mode') === 'queue') return json({ queue: { noofslots: queue.size, slots: [...queue].map((nzo_id) => ({ nzo_id, status: 'Downloading' })) } })
      else if (q.get('mode') === 'history') return json({ history: { noofslots: 0, slots: [] } })
      return json({ status: true })
    }
    return json({ results: [] })
  })
  await new Promise((done) => service.listen(0, '127.0.0.1', done))
  const origin = 'http://127.0.0.1:' + service.address().port
  let server
  try {
    const roots = { movies_dir: path.join(dir, 'movies'), tv_dir: path.join(dir, 'tv'), staging_dir: path.join(dir, 'stage') }
    const folder = path.join(roots.tv_dir, 'Night Ferry [tmdbid-9101]', 'Season 01')
    await fs.mkdir(folder, { recursive: true })
    await fs.mkdir(path.join(dir, 'done'))
    server = await startStrimi({ mediaOrigin, dataDir: dir, more: {
      STRIMI_TMDB_URL: origin, STRIMI_TMDB_API_KEY: 'test',
      STRIMI_ACQUIRE_CONFIG_JSON: JSON.stringify({
        roots, feeds: [{ id: 'test', name: 'Test', protocol: 'newznab', url: origin + '/feed' }],
        sabnzbd: { url: origin, api_key: 'test', complete_dir: path.join(dir, 'done'), min_free_gib: 0 },
      }),
    } })
    await server.code('Test Owner', 'jf-test-owner')
    const db = new DatabaseSync(path.join(dir, 'data/acquire.db'), { timeout: 5000 })
    try {
      for (const ep of [1, 2, 3]) {
        const file = path.join(folder, `Night Ferry - S01E0${ep}.mkv`)
        await fs.writeFile(file, 'film')
        db.prepare("INSERT INTO acquire_files VALUES ('tv',9101,1,?,?,4)").run(ep, file)
      }
    } finally {
      db.close()
    }
    await run(server, feed)
  } finally {
    await server?.stop()
    service.closeAllConnections()
    await new Promise((done) => service.close(done))
    await fs.rm(dir, { recursive: true, force: true })
  }
}
