/** Starts the real server program for a check, in a directory of its own. */
import { execFile, spawn } from 'node:child_process'
import fs from 'node:fs/promises'
import net from 'node:net'
import os from 'node:os'
import path from 'node:path'
import { promisify } from 'node:util'
import { MEDIA_TOKEN } from './media-server.mjs'

const run = promisify(execFile)
export const ROOT = path.resolve(import.meta.dirname, '../..')
export const BINARY = process.env.STRIMI_BINARY ?? path.join(ROOT, 'target/release/strimi-server')
export const GATE_SECRET = 'bench-gate-secret'

export async function freePort() {
  const server = net.createServer()
  await new Promise((done) => server.listen(0, '127.0.0.1', done))
  const { port } = server.address()
  await new Promise((done) => server.close(done))
  return port
}

export async function startStrimi({ mediaOrigin, demo = false, port, dataDir } = {}) {
  const bind = `127.0.0.1:${port ?? (await freePort())}`
  const temporary = dataDir === undefined
  const dir = dataDir ?? (await fs.mkdtemp(path.join(os.tmpdir(), 'strimi-bench-')))
  const env = {
    PATH: process.env.PATH,
    STRIMI_BIND: bind,
    STRIMI_DATA_DIR: path.join(dir, 'data'),
    STRIMI_GATE_SECRET: GATE_SECRET,
    ...(mediaOrigin && { STRIMI_MEDIA_UPSTREAM_URL: mediaOrigin, STRIMI_MEDIA_UPSTREAM_TOKEN: MEDIA_TOKEN }),
    ...(demo && { STRIMI_DEMO: '1' }),
    ...(process.env.STRIMI_WEB_DIR && { STRIMI_WEB_DIR: process.env.STRIMI_WEB_DIR }),
  }
  const started = performance.now()
  const child = spawn(BINARY, ['serve'], { env, stdio: ['ignore', 'ignore', 'pipe'] })
  const errors = []
  child.stderr.on('data', (chunk) => errors.push(String(chunk)))
  const exited = new Promise((done) => child.once('exit', done))
  const origin = `http://${bind}`
  while (true) {
    if (child.exitCode !== null) throw new Error(`The server stopped: ${errors.join('')}`)
    if (performance.now() - started > 10_000) {
      child.kill('SIGKILL')
      throw new Error('The server did not start within ten seconds')
    }
    try {
      if ((await fetch(`${origin}/healthz`)).ok) break
    } catch {
      await new Promise((done) => setTimeout(done, 1))
    }
  }
  return {
    origin,
    env,
    pid: child.pid,
    errors,
    coldStartMs: performance.now() - started,
    /** Signs somebody in with a real one-time code, and returns their cookie. */
    async signIn(name) {
      const { stdout } = await run(BINARY, ['sign-in-code', name], { env })
      const response = await fetch(`${origin}/api/session`, {
        method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ code: stdout.trim() }),
      })
      if (response.status !== 204) throw new Error(`Sign in answered ${response.status}`)
      return response.headers.get('set-cookie').split(';')[0]
    },
    async stop() {
      child.kill('SIGTERM')
      const late = setTimeout(() => child.kill('SIGKILL'), 3_000)
      await exited
      clearTimeout(late)
      if (temporary) await fs.rm(dir, { recursive: true, force: true })
    },
  }
}

/** Calls the API as one person. */
export function client(origin, cookie) {
  return async (method, route, body) => {
    const response = await fetch(`${origin}${route}`, {
      method,
      headers: { Cookie: cookie, ...(body && { 'Content-Type': 'application/json' }) },
      ...(body && { body: JSON.stringify(body) }),
    })
    const text = await response.text()
    const isJson = response.headers.get('content-type')?.includes('json')
    return { status: response.status, headers: response.headers, body: isJson && text ? JSON.parse(text) : text }
  }
}
