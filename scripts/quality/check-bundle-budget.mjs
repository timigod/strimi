#!/usr/bin/env node
/** Weighs what a first visit downloads, and checks that the player waits. */
import fs from 'node:fs'
import path from 'node:path'
import { gzipSync } from 'node:zlib'

const DIST = path.resolve(import.meta.dirname, '../../apps/web/dist')
export const SHELL_BUDGET = 25 * 1024

export function measureBundle() {
  const size = (file) => gzipSync(fs.readFileSync(path.join(DIST, file)), { level: 9 }).length
  const html = fs.readFileSync(path.join(DIST, 'index.html'), 'utf8')
  const linked = [...html.matchAll(/(?:src|href)="\/([^"]+\.(?:js|css))"/g)].map((match) => match[1])
  // Follow static imports too: they download with the page.
  const eager = new Set(linked)
  for (const file of eager) {
    if (!file.endsWith('.js')) continue
    const code = fs.readFileSync(path.join(DIST, file), 'utf8')
    for (const match of code.matchAll(/(?:from|import)\s*"\.\/([^"]+\.js)"/g)) eager.add(`assets/${match[1]}`)
  }
  const shell = Object.fromEntries(['index.html', ...eager].map((file) => [file, size(file)]))
  const lazy = Object.fromEntries(fs.readdirSync(path.join(DIST, 'assets'))
    .map((file) => `assets/${file}`).filter((file) => !eager.has(file)).map((file) => [file, size(file)]))
  const total = Object.values(shell).reduce((sum, bytes) => sum + bytes, 0)
  return { shell, lazy, total }
}

if (process.argv[1] === import.meta.filename) {
  const { shell, lazy, total } = measureBundle()
  const kib = (bytes) => `${(bytes / 1024).toFixed(2)} KiB`
  for (const [file, bytes] of Object.entries(shell)) console.log(`  shell  ${kib(bytes).padStart(11)}  ${file}`)
  for (const [file, bytes] of Object.entries(lazy)) console.log(`  later  ${kib(bytes).padStart(11)}  ${file}`)
  const eagerPlayer = Object.keys(shell).filter((file) => /hls|styled|playback|controls|ass-|font-names/.test(file))
  if (eagerPlayer.length > 0) {
    console.error(`The player loads with the shell: ${eagerPlayer.join(', ')}`)
    process.exit(1)
  }
  if (total > SHELL_BUDGET) {
    console.error(`The shell is ${kib(total)} gzipped. The budget is ${kib(SHELL_BUDGET)}.`)
    process.exit(1)
  }
  console.log(`Bundle budget passed: ${kib(total)} of ${kib(SHELL_BUDGET)} gzipped, HTML, CSS and code.`)
}
