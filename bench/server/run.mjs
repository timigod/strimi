#!/usr/bin/env node
/** Starts the real program many times, and checks its stream contract over HTTP. */
import fs from 'node:fs/promises'
import path from 'node:path'
import { OUT as FIXTURES } from '../fixtures/generate.mjs'
import { startMediaServer } from '../lib/media-server.mjs'
import { main, percentile, round } from '../lib/report.mjs'
import { BINARY, client, GATE_SECRET, startStrimi } from '../lib/strimi.mjs'

const LIMITS = { coldStartMs: 500, idleRssMiB: 64, gateP95Ms: 25 }
const STARTS = 15
const GATE_REQUESTS = 3_000
const AT_ONCE = 16

const rssMiB = async (pid) => {
  const status = await fs.readFile(`/proc/${pid}/status`, 'utf8')
  return Number(/^VmRSS:\s+(\d+) kB/m.exec(status)[1]) / 1024
}

await main('server', 90_000, async ({ check, measured }) => {
  const media = await startMediaServer()
  const running = []
  try {
    const starts = []
    for (let index = 0; index < STARTS; index += 1) {
      const server = await startStrimi({ mediaOrigin: media.origin })
      starts.push(server.coldStartMs)
      await server.stop()
    }
    measured.coldStartMs = { median: round(percentile(starts, 0.5)), p95: round(percentile(starts, 0.95)), runs: STARTS }
    check('cold start to first healthy answer, p95', measured.coldStartMs.p95 <= LIMITS.coldStartMs, starts)
    measured.binaryMiB = round((await fs.stat(BINARY)).size / 1024 / 1024)

    const strimi = await startStrimi({ mediaOrigin: media.origin })
    running.push(strimi)
    await new Promise((done) => setTimeout(done, 2_000))
    measured.idleRssMiB = round(await rssMiB(strimi.pid))
    check('idle memory', measured.idleRssMiB <= LIMITS.idleRssMiB, measured.idleRssMiB)

    const ada = client(strimi.origin, await strimi.signIn('Ada'))
    const titles = (await ada('GET', '/api/titles')).body.titles
    const open = async (extra) => (await ada('POST', '/api/watch/leases', { itemId: titles[0].id, maxBitrate: 4_000_000, ...extra })).body
    const text = async (url) => (await fetch(strimi.origin + url)).text()
    const segmentOf = async (lease) => {
      const master = await text(lease.masterUrl)
      const playlist = await text(master.trim().split('\n').at(-1))
      return { master, playlist, url: playlist.split('\n').find((line) => line.startsWith('/')) }
    }
    const direct = async (url, headers) => fetch(strimi.origin + url, { headers })
    const gate = (url, headers) => fetch(`${strimi.origin}/api/internal/stream-gate`, {
      headers: { 'X-Strimi-Gate-Secret': GATE_SECRET, 'X-Forwarded-Method': 'GET', 'X-Forwarded-Uri': url, ...headers },
    })
    /** Whether both ways of serving media give this answer. */
    const both = async (name, url, status) => {
      const answers = [(await direct(url)).status, (await gate(url)).status]
      check(name, answers.every((answer) => answer === status), answers)
    }

    const first = await open()
    const { master, playlist, url } = await segmentOf(first)
    check('playlists hold only signed addresses', [master, playlist].every((body) =>
      !body.includes('ApiKey') && !body.includes(media.origin)
      && body.split('\n').filter((line) => line && !line.startsWith('#')).every((line) => line.startsWith('/stream/v1/'))))
    await both('a signed segment is served', url, 200)

    const parts = url.split('/')
    for (const [name, index] of [['key', 3], ['lease', 4], ['generation', 5], ['handle', 6], ['expiry', 7], ['tag', 8]]) {
      const forged = parts.with(index, /^\d+$/.test(parts[index]) ? String(Number(parts[index]) + 1)
        : `${parts[index][0] === 'A' ? 'B' : 'A'}${parts[index].slice(1)}`).join('/')
      await both(`a changed ${name} is refused`, forged, 401)
    }

    const whole = await fs.readFile(path.join(FIXTURES, 'high/0.ts'))
    const ranged = await direct(url, { Range: 'bytes=188-563' })
    const bytes = Buffer.from(await ranged.arrayBuffer())
    check('a byte range answers 206 with those exact bytes', ranged.status === 206
      && ranged.headers.get('content-range') === `bytes 188-563/${whole.length}` && bytes.equals(whole.subarray(188, 564)),
    { status: ranged.status, range: ranged.headers.get('content-range') })
    const end = await direct(url, { Range: 'bytes=-500' })
    check('the last bytes can be asked for alone', end.status === 206
      && end.headers.get('content-range') === `bytes ${whole.length - 500}-${whole.length - 1}/${whole.length}`
      && Buffer.from(await end.arrayBuffer()).equals(whole.subarray(-500)), { status: end.status, range: end.headers.get('content-range') })
    const beyond = await direct(url, { Range: `bytes=${whole.length + 1}-` })
    check('a range past the end answers 416', beyond.status === 416, beyond.status)

    const times = []
    let left = GATE_REQUESTS
    const started = performance.now()
    await Promise.all(Array.from({ length: AT_ONCE }, async () => {
      while (left > 0) {
        left -= 1
        const at = performance.now()
        const answer = await gate(url)
        await answer.arrayBuffer()
        times.push(performance.now() - at)
        if (answer.status !== 200) throw new Error(`The gate answered ${answer.status}`)
      }
    }))
    measured.gate = {
      requests: GATE_REQUESTS, atOnce: AT_ONCE, medianMs: round(percentile(times, 0.5), 2),
      p95Ms: round(percentile(times, 0.95), 2), perSecond: Math.round(GATE_REQUESTS / ((performance.now() - started) / 1000)),
    }
    check('gate answer, p95', measured.gate.p95Ms <= LIMITS.gateP95Ms, measured.gate)

    const second = await open({ replaces: { leaseId: first.leaseId, generation: first.generation } })
    await both('the old generation is refused after a swap', url, 403)
    const next = (await segmentOf(second)).url
    await both('the new generation is served', next, 200)

    const at = performance.now()
    await ada('POST', `/api/watch/leases/${second.leaseId}/revoke`)
    const refused = await direct(next)
    measured.revokeToRefusalMs = round(performance.now() - at, 2)
    check('the first request after revoking is refused', refused.status === 403, refused.status)
    await both('a revoked lease stays refused', next, 403)

    const third = (await segmentOf(await open())).url
    await both('a new lease works again', third, 200)
    await ada('POST', '/api/session/everywhere')
    await both('signing out everywhere refuses open streams', third, 403)

    for (let wait = 0; media.stops.length < 3 && wait < 60; wait += 1) await new Promise((done) => setTimeout(done, 50))
    check('every encoding was stopped by name', media.stops.length === 3
      && media.stops.every((stop) => /^strimi-.+/.test(stop.deviceId) && /^play\d+$/.test(stop.playSessionId)), media.stops)
    check('no cookie and no token in an address reached the media server',
      media.requests.every((request) => !request.headerNames.includes('cookie') && !/api_?key/i.test(request.raw)))
    measured.busyRssMiB = round(await rssMiB(strimi.pid))
    check('the server logged no errors', strimi.errors.length === 0, strimi.errors)
  } finally {
    await Promise.all(running.map((server) => server.stop()))
    await media.close()
  }
})
