/** Finds the Caddy this is checked against, or downloads it once and verifies it. */
import { execFile } from 'node:child_process'
import { createHash } from 'node:crypto'
import fs from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import { promisify } from 'node:util'

const run = promisify(execFile)
export const VERSION = '2.11.9'
/** From caddy_2.11.9_checksums.txt in the release. */
const SHA512 = {
  x64: ['amd64', '0e85544340290a16ce4bfb76fe7d65e9de1bf3a6e67f5ccfff30b30d27ea4c73e078077b7bf3e58ae60b6b12e44327705287059c775bca5782e8ee85ea7edd75'],
}

export async function findCaddy() {
  const cache = path.join(process.env.XDG_CACHE_HOME ?? path.join(os.homedir(), '.cache'), 'strimi-bench', `caddy-${VERSION}`)
  const cached = path.join(cache, 'caddy')
  for (const candidate of [process.env.STRIMI_CADDY_BIN, cached, '/usr/bin/caddy', '/usr/local/bin/caddy']) {
    if (!candidate) continue
    try {
      const { stdout } = await run(candidate, ['version'])
      return { path: candidate, version: stdout.trim().split(' ')[0] }
    } catch { /* not this one */ }
  }
  const [arch, expected] = SHA512[process.arch] ?? []
  if (!expected || process.platform !== 'linux') throw new Error('Set STRIMI_CADDY_BIN to a Caddy program')
  const url = `https://github.com/caddyserver/caddy/releases/download/v${VERSION}/caddy_${VERSION}_linux_${arch}.tar.gz`
  const response = await fetch(url, { signal: AbortSignal.timeout(60_000) })
  if (!response.ok) throw new Error(`Downloading Caddy answered ${response.status}`)
  const archive = Buffer.from(await response.arrayBuffer())
  if (createHash('sha512').update(archive).digest('hex') !== expected) throw new Error('The Caddy download is not the released file')
  await fs.mkdir(cache, { recursive: true })
  await fs.writeFile(path.join(cache, 'caddy.tar.gz'), archive)
  await run('tar', ['-xzf', path.join(cache, 'caddy.tar.gz'), '-C', cache, 'caddy'])
  return { path: cached, version: `v${VERSION}` }
}
