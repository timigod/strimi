// Hold a completed response until the desktop has navigated away. The real
// server owns sign-in and lease state, including the readback after each case.
import { createServer } from 'node:http'
import { readFile } from 'node:fs/promises'

export async function delayedResponses(server) {
  const poster = await readFile(new URL('../fixtures/art/harbor.jpg', import.meta.url))
  // Blood can run both tests concurrently. Give each its own barrier and
  // connection state so taking artwork offline cannot drop a real lease.
  const barrier = () => ({ pending: Promise.withResolvers(), release: Promise.withResolvers() })
  const gates = { art: barrier(), playback: barrier() }
  let leases = 0
  let revoked = 0
  let failedStops = 0
  let posters = 0
  let offline = false
  let streams = 0
  const proxy = createServer(async (req, res) => {
    const art = req.url.startsWith('/art/')
    const path = art ? req.url.slice(4) : req.url
    const lane = art ? 'art' : 'playback'
    const { pending, release } = gates[lane]
    const hold = async () => {
      pending.resolve()
      await release.promise
    }
    if (path === '/waiting') {
      await pending.promise
      return res.writeHead(204).end()
    }
    if (path === '/release') {
      release.resolve()
      gates[lane] = barrier()
      return res.writeHead(204).end()
    }
    if (path === '/clean') {
      return res.writeHead(server.openLeases('Delayed Test') === 0 ? 204 : 409).end()
    }
    if (art && (path === '/online' || path === '/offline')) {
      offline = path === '/offline'
      return res.writeHead(204).end()
    }
    if (path === '/held.jpg' || path === '/queued.jpg') {
      if (path === '/held.jpg') await hold()
      posters++
      if (offline && path === '/queued.jpg') {
        // Drop the connection mid-transfer. Closing a reused socket before
        // headers allows a transparent retry, losing the one-request witness.
        res.writeHead(200, { 'Content-Length': poster.length })
        return res.write(poster.subarray(0, 10), () => res.destroy())
      }
      return res.writeHead(200, { 'Content-Type': 'image/jpeg' }).end(poster)
    }
    if (path === '/api/watch/stop') {
      failedStops++
      return res.writeHead(503).end()
    }
    if (path.startsWith('/stream/')) streams++
    if (art && offline) return res.destroy()
    const response = await fetch(server.origin + path, {
      method: req.method,
      headers: { cookie: req.headers.cookie ?? '', 'Content-Type': 'application/json' },
      body: req.method === 'POST' ? Buffer.concat(await req.toArray()) : undefined,
    })
    const bytes = Buffer.from(await response.arrayBuffer())
    if (path === '/api/watch/leases' && response.ok && ++leases <= 3) await hold()
    if (path.endsWith('/revoke') && response.ok) revoked++
    if (response.headers.has('set-cookie')) res.setHeader('set-cookie', response.headers.get('set-cookie'))
    res.writeHead(response.status).end(bytes)
  })
  await new Promise((resolve) => proxy.listen(0, '127.0.0.1', resolve))
  return {
    origin: 'http://127.0.0.1:' + proxy.address().port,
    check() {
      if (leases !== 4 || revoked !== 4 || failedStops !== 1 || streams || posters !== 4 || server.openLeases('Delayed Test')) {
        throw new Error(`Unexpected cleanup: ${leases} leases, ${revoked} revokes, ${failedStops} failed stops, ${streams} streams, ${posters} posters`)
      }
    },
    close() {
      for (const gate of Object.values(gates)) { gate.release.resolve(); gate.pending.resolve() }
      proxy.closeAllConnections()
      proxy.close()
    },
  }
}
