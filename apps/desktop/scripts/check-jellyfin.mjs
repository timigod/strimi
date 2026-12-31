// A local wire fixture for direct sign-in, library reads, static playback and reporting.
import { spawn } from 'node:child_process'
import { readFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import { randomUUID } from 'node:crypto'

const movie = await readFile(new URL('../artifacts/check.mkv', import.meta.url))
const item = {
  Id: '42', Name: 'A & B', Type: 'Movie', RunTimeTicks: 30_000_000,
  UserData: { PlaybackPositionTicks: 12_000_000 },
}
const token = randomUUID()
const events = []
const server = createServer(async (req, res) => {
  const url = new URL(req.url, 'http://localhost')
  const json = (value) => {
    res.writeHead(200, { 'Content-Type': 'application/json' })
    res.end(JSON.stringify(value))
  }
  const denied = () => { res.writeHead(401).end() }
  const read = async () => JSON.parse(Buffer.concat(await req.toArray()).toString())
  if (url.pathname === '/Users/AuthenticateByName' && req.method === 'POST') {
    const { Username, Pw } = await read()
    if (Username !== 'Test viewer' || Pw !== 'fixture') return denied()
    return json({ User: { Id: 'viewer' }, AccessToken: token })
  }
  if (url.pathname === '/Videos/42/stream') {
    if (url.search !== '?static=true' || req.headers['x-emby-token'] !== token) return denied()
    events.push('stream')
    res.writeHead(200, { 'Content-Type': 'video/x-matroska', 'Content-Length': movie.length })
    return res.end(movie)
  }
  if (!req.headers.authorization?.includes(`Token="${token}"`)) return denied()
  switch (url.pathname) {
    case '/UserViews': return json({ Items: [{ Id: 'films', Name: 'Films' }] })
    case '/UserItems/Resume': return json({ Items: [item] })
    case '/Items/Latest': return json([item])
    case '/Items': return json({ Items: url.searchParams.get('SearchTerm') === item.Name ? [item] : [] })
    case '/Users/viewer/Items/42': return json(item)
    case '/Sessions/Playing':
    case '/Sessions/Playing/Progress':
    case '/Sessions/Playing/Stopped': {
      const body = await read()
      if (req.method !== 'POST' || body.ItemId !== '42' || body.PlayMethod !== 'DirectPlay') return denied()
      events.push(body.PositionTicks)
      return res.writeHead(204).end()
    }
    case '/Sessions/Logout': events.push('logout'); return res.writeHead(204).end()
    default: return res.writeHead(404).end()
  }
})
await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve))
try {
  const child = spawn('blood', ['test', '-k', 'loopback direct'], {
    cwd: new URL('../', import.meta.url), stdio: 'inherit',
    env: { ...process.env, STRIMI_TEST_JELLYFIN: `http://127.0.0.1:${server.address().port}` },
  })
  const status = await new Promise((resolve, reject) => {
    child.once('error', reject)
    child.once('close', resolve)
  })
  if (status !== 0 || events.join(',') !== '0,stream,10000000,14000000,logout') {
    throw new Error('Incomplete direct playback or incorrect event order')
  }
} finally {
  server.closeAllConnections()
  server.close()
}
