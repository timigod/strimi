#!/usr/bin/env node
/**
 * Refuses GPL, LGPL and AGPL everywhere: in every package and crate the lock
 * files name, tools and other platforms included, and in the built web app.
 */
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { freeOfCopyleft } from './licences.mjs'

const ROOT = path.resolve(import.meta.dirname, '../..')
const DIST = path.join(ROOT, 'apps/web/dist')
const read = (file) => fs.readFileSync(path.join(ROOT, file), 'utf8')
const refused = []

/** Everything package-lock.json names, except links to this repository's own packages. */
const lock = Object.entries(JSON.parse(read('package-lock.json')).packages).filter(([, entry]) => !entry.link)
for (const [folder, entry] of lock) {
  const { license } = entry.license ? entry : JSON.parse(read(path.join(folder, 'package.json')))
  if (typeof license !== 'string' || !freeOfCopyleft(license)) refused.push(`${folder || 'this repository'} ${entry.version ?? ''}: ${license ?? 'no licence'}`)
}

/** Everything Cargo.lock names. Cargo knows the licence of each, for every platform. */
const metadata = JSON.parse(execFileSync('cargo', ['metadata', '--format-version', '1', '--locked'], {
  cwd: ROOT, maxBuffer: 1 << 28, stdio: ['ignore', 'pipe', 'inherit'],
}))
const licences = new Map(metadata.packages.map((entry) => [`${entry.name} ${entry.version}`, entry.license]))
const crates = [...read('Cargo.lock').matchAll(/^name = "(.+)"\nversion = "(.+)"$/gm)].map(([, name, version]) => `${name} ${version}`)
for (const crate of crates) {
  const licence = licences.get(crate)
  if (!licence || !freeOfCopyleft(licence)) refused.push(`${crate}: ${licence ?? 'no licence'}`)
}

/** The build, read as bytes, so that a licence inside a binary file is found too. */
const MARKS = /\b[AL]?GPL(?:v?\d|-\d|\b)|GNU (?:Lesser |Library |Affero )?General Public|\b(?:jassub|rvfc-polyfill|fribidi)\b/i
const built = fs.readdirSync(DIST, { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile())
  .map((entry) => path.join(entry.parentPath, entry.name))
for (const file of built) {
  const mark = MARKS.exec(fs.readFileSync(file, 'latin1'))
  if (mark) refused.push(`${path.relative(ROOT, file)}: contains "${mark[0]}"`)
}

if (lock.length === 0 || crates.length === 0 || built.length === 0) refused.push('One of the three lists is empty. Build the web app first.')
if (refused.length > 0) {
  console.error(`These cannot be used here:\n  ${refused.join('\n  ')}`)
  process.exit(1)
}
console.log(`Licence check passed: ${lock.length} npm packages, ${crates.length} crates and ${built.length} built files, none under GPL, LGPL or AGPL.`)
