#!/usr/bin/env node
/** Runs deploy/caddy/Caddyfile in a real Caddy, in front of the real server. */
import { execFile, spawn } from 'node:child_process'
import fs from 'node:fs/promises'
import path from 'node:path'
import { promisify } from 'node:util'
import { OUT as FIXTURES } from '../fixtures/generate.mjs'
import { MEDIA_TOKEN, startMediaServer, TAG } from '../lib/media-server.mjs'
import { main } from '../lib/report.mjs'
import { client, endWithUs, freePort, GATE_SECRET, ROOT, startStrimi } from '../lib/strimi.mjs'
import { findCaddy } from './caddy-binary.mjs'

const CADDYFILE = path.join(ROOT, 'deploy/caddy/Caddyfile')

await main('caddy', 60_000, async ({ check, measured }) => {
  const binary = await findCaddy()
  measured.version = binary.version
  const media = await startMediaServer()
  const strimi = await startStrimi({ mediaOrigin: media.origin })
  let stopped = false
  const site = `http://127.0.0.1:${await freePort()}`
  const env = {
    PATH: process.env.PATH, HOME: strimi.env.STRIMI_DATA_DIR, STRIMI_SITE: site,
    STRIMI_APP: new URL(strimi.origin).host, STRIMI_MEDIA: new URL(media.origin).host, STRIMI_GATE_SECRET: GATE_SECRET,
  }
  const args = ['--config', CADDYFILE, '--adapter', 'caddyfile']
  const valid = await promisify(execFile)(binary.path, ['validate', ...args], { env }).then(() => true, (error) => error.stderr)
  check('the Caddyfile is valid', valid === true, valid)
  const caddy = endWithUs(spawn(binary.path, ['run', ...args], { env, stdio: ['ignore', 'ignore', 'pipe'] }))
  const exited = new Promise((done) => caddy.once('exit', done))
  let log = ''
  caddy.stderr.on('data', (chunk) => (log += chunk))
  try {
    for (let tries = 0; ; tries += 1) {
      if (await fetch(`${site}/healthz`).then((answer) => answer.ok, () => false)) break
      if (tries > 200) throw new Error(`Caddy did not start: ${log}`)
      await new Promise((done) => setTimeout(done, 25))
    }
    const cookie = await strimi.signIn('Ada')
    const ada = client(site, cookie)
    const { titles } = (await ada('GET', '/api/titles')).body
    const lease = (await ada('POST', '/api/watch/leases', { itemId: titles[0].id, maxBitrate: 4_000_000 })).body
    const text = async (url) => (await fetch(site + url)).text()
    const playlist = await text((await text(lease.masterUrl)).trim().split('\n').at(-1))
    const segment = playlist.split('\n').find((line) => line.startsWith('/'))
    const whole = await fs.readFile(path.join(FIXTURES, 'high/0.ts'))
    const forUpstream = () => media.requests.filter((request) => request.raw.includes('/hls1/'))

    const full = await fetch(site + segment, { headers: { Cookie: cookie } })
    check('a segment arrives whole', full.status === 200 && Buffer.from(await full.arrayBuffer()).equals(whole), full.status)
    const seen = forUpstream().at(-1)
    check('the media server gets path and query exactly once encoded',
      seen.raw === `/Videos/${titles[0].id}/hls1/high/0.ts?PlaySessionId=play1&Tag=${TAG}`, seen.raw)
    check('Caddy fetched it, and the server did not', !strimi.errors.length && seen.status === 200)
    check('the browser cookie stays here', seen.cookie === undefined, seen.cookie)
    check('the media server cookie stays there', full.headers.get('set-cookie') === null, full.headers.get('set-cookie'))
    check('nothing about the gate is sent back', ![...full.headers].flat().some((part) => part.includes(MEDIA_TOKEN) || part.startsWith('x-gate')))
    check('media is never cached', full.headers.get('cache-control') === 'private, no-store', full.headers.get('cache-control'))

    const ranged = await fetch(site + segment, { headers: { Range: 'bytes=1000-1999' } })
    check('a byte range answers 206 with those exact bytes', ranged.status === 206
      && ranged.headers.get('content-range') === `bytes 1000-1999/${whole.length}`
      && ranged.headers.get('accept-ranges') === 'bytes'
      && Buffer.from(await ranged.arrayBuffer()).equals(whole.subarray(1000, 2000)), ranged.status)
    const end = await fetch(site + segment, { headers: { Range: 'bytes=-500' } })
    check('the last bytes can be asked for alone', end.status === 206
      && end.headers.get('content-range') === `bytes ${whole.length - 500}-${whole.length - 1}/${whole.length}`
      && Buffer.from(await end.arrayBuffer()).equals(whole.subarray(-500)), end.status)
    const head = await fetch(site + segment, { method: 'HEAD' })
    check('HEAD works', head.status === 200 && head.headers.get('content-length') === String(whole.length), head.status)

    const spoofed = await fetch(site + segment, { headers: {
      'X-Gate-Path': '/Items', 'X-Gate-Upstream-Auth': 'mine', 'X-Forwarded-Uri': '/other', 'X-Strimi-Gate-Secret': 'mine',
    } })
    check('headers a browser makes up change nothing', Buffer.from(await spoofed.arrayBuffer()).equals(whole), spoofed.status)

    const named = await Promise.all(['/healthz', '/app', '/nope', '/api/internal/stream-gate', segment, '/stream/v1/a/b/1/c/9/d/segment.ts']
      .map(async (url) => {
        const { status, headers } = await fetch(site + url)
        return { url: url.slice(0, 30), status, via: headers.get('via'), server: headers.get('server') }
      }))
    check('no answer names the programs behind it', named.every(({ via, server }) => via === null && server === null), named)

    const others = await Promise.all([lease.fonts[0].url, lease.trickplay.urls[0], lease.subtitles[0].url].map((url) => fetch(site + url)))
    check('fonts, previews and subtitles arrive', others.every((answer) => answer.status === 200), others.map((answer) => answer.status))

    const refusals = async (name, status, url, init) => {
      const before = forUpstream().length
      const answer = await fetch(site + url, init)
      check(name, answer.status === status && forUpstream().length === before, answer.status)
    }
    await refusals('the gate cannot be reached from outside', 404, '/api/internal/stream-gate', { headers: { 'X-Strimi-Gate-Secret': GATE_SECRET } })
    await refusals('a changed address is refused', 401, segment.replace(/\/\d+\/([\w-]+)\/segment/, '/99/$1/segment'))
    await refusals('a playlist renamed to look like media is refused', 401, lease.masterUrl.replace('master.m3u8', 'master.ts'))
    await refusals('a write is refused', 403, segment, { method: 'POST' })
    await ada('POST', `/api/watch/leases/${lease.leaseId}/revoke`)
    await refusals('the first request after revoking is refused', 403, segment)

    const again = (await ada('POST', '/api/watch/leases', { itemId: titles[0].id, maxBitrate: 4_000_000 })).body
    const list = await text((await text(again.masterUrl)).trim().split('\n').at(-1))
    const open = list.split('\n').find((line) => line.startsWith('/'))
    check('a new lease works again', (await fetch(site + open)).status === 200)
    await strimi.stop()
    stopped = true
    await refusals('no answer from the gate means no media', 502, open)
    const broken = await fetch(site + open)
    check('an error names no program either', broken.status === 502 && !broken.headers.has('via') && !broken.headers.has('server'), [...broken.headers])
  } finally {
    caddy.kill('SIGTERM')
    const late = setTimeout(() => caddy.kill('SIGKILL'), 3_000)
    await exited
    clearTimeout(late)
    if (!stopped) await strimi.stop()
    await media.close()
  }
})
