#!/usr/bin/env node
/** Weighs every first-visit resource and checks that the player waits. */
import { parse } from 'parse5'
import fs from 'node:fs'
import path from 'node:path'
import { gzipSync } from 'node:zlib'

const DIST = path.resolve(import.meta.dirname, '../../apps/web/dist')
export const SHELL_BUDGET = 25 * 1024

export function measureBundle() {
  const size = (file) => gzipSync(fs.readFileSync(path.join(DIST, file)), { level: 9 }).length
  const html = fs.readFileSync(path.join(DIST, 'index.html'), 'utf8')
  const graph = JSON.parse(fs.readFileSync(path.join(DIST, 'bundle-modules.json'), 'utf8'))
  const eager = new Set()
  const visit = (node) => {
    const attr = Object.fromEntries((node.attrs ?? []).map(({ name, value }) => [name, value]))
    const link = node.tagName === 'link' && attr.rel?.toLowerCase().split(/\s+/).some((rel) =>
      ['stylesheet', 'modulepreload', 'preload'].includes(rel))
    const address = link ? attr.href : node.tagName === 'script' && attr.src
    if (address) {
      const url = new URL(address, 'https://strimi.invalid/')
      if (url.origin !== 'https://strimi.invalid') throw new Error('External resource in the shell')
      eager.add(decodeURIComponent(url.pathname.slice(1)))
    }
    node.childNodes?.forEach(visit)
  }
  visit(parse(html))
  // A signed-out visit also loads the sign-in page and all its static dependencies.
  const signIn = Object.keys(graph).find((file) => graph[file].signIn)
  if (!signIn) throw new Error('Missing sign-in page in the bundle graph')
  eager.add(signIn)
  for (const file of eager) {
    if (graph[file]?.player) throw new Error('The player loads with the shell in ' + file)
    for (const dependency of graph[file]?.imports ?? []) eager.add(dependency)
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
  if (total >= SHELL_BUDGET) {
    console.error(`The shell is ${kib(total)} gzipped. The budget is ${kib(SHELL_BUDGET)}.`)
    process.exit(1)
  }
  console.log(`Bundle budget passed: ${kib(total)} of ${kib(SHELL_BUDGET)} gzipped, HTML, CSS and code.`)
}
