#!/usr/bin/env node
/**
 * Checks the licence of every crate in the server, and writes their texts.
 *
 *   node scripts/quality/rust-notices.mjs [output file] [target triple]
 */
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'

const ROOT = path.resolve(import.meta.dirname, '../..')
const ALLOWED = new Set([
  'MIT', 'MIT-0', 'Apache-2.0', 'Apache-2.0 WITH LLVM-exception', 'ISC', 'BSD-2-Clause', 'BSD-3-Clause', 'Zlib',
  'Unicode-3.0', 'Unlicense', 'CC0-1.0', '0BSD', 'BSL-1.0', 'CDLA-Permissive-2.0', 'OpenSSL',
])
const TEXT = /^(licen[cs]e|copying|copyright|notice|unlicense)[^/]*$/i

/** Whether a licence expression can be met with allowed licences only. */
export function acceptable(expression) {
  const tokens = expression.replaceAll('/', ' OR ').match(/[()]|[^\s()]+/g) ?? []
  let at = 0
  const one = () => {
    if (tokens[at] === '(') {
      at += 1
      const inner = any()
      at += 1
      return inner
    }
    let name = tokens[at++]
    if (tokens[at] === 'WITH') {
      name = `${name} WITH ${tokens[at + 1]}`
      at += 2
    }
    return ALLOWED.has(name)
  }
  const all = () => {
    let fine = one()
    while (tokens[at] === 'AND') {
      at += 1
      fine = one() && fine
    }
    return fine
  }
  const any = () => {
    let fine = all()
    while (tokens[at] === 'OR') {
      at += 1
      fine = all() || fine
    }
    return fine
  }
  return any() && at === tokens.length
}

const [output, target] = process.argv.slice(2)
const args = ['metadata', '--format-version', '1', '--locked', ...(target ? ['--filter-platform', target] : [])]
const { packages, resolve } = JSON.parse(execFileSync('cargo', args, { cwd: ROOT, maxBuffer: 1 << 28, stdio: ['ignore', 'pipe', 'inherit'] }))
const byId = new Map(packages.map((entry) => [entry.id, entry]))
const nodes = new Map(resolve.nodes.map((node) => [node.id, node]))
const linked = new Set([packages.find((entry) => entry.name === 'strimi-server').id])
// A set visits what is added to it while it is being walked.
for (const id of linked) {
  for (const { pkg, dep_kinds: kinds } of nodes.get(id).deps) if (kinds.some(({ kind }) => kind === null)) linked.add(pkg)
}
const crates = [...linked].map((id) => byId.get(id)).filter((entry) => entry.source)
  .sort((a, b) => `${a.name} ${a.version}`.localeCompare(`${b.name} ${b.version}`))
const refused = crates.filter((entry) => !entry.license || !acceptable(entry.license))
if (refused.length > 0) {
  console.error(`These crates cannot ship:\n  ${refused.map((entry) => `${entry.name} ${entry.version}: ${entry.license}`).join('\n  ')}`)
  process.exit(1)
}

if (output) {
  const apache = fs.readFileSync(path.join(ROOT, 'LICENSE-APACHE'), 'utf8').trim()
  const mit = fs.readFileSync(path.join(ROOT, 'LICENSE-MIT'), 'utf8').split(/^Copyright.*\n/m)[1].trim()
  const numbers = new Map()
  const index = crates.map((entry) => {
    const folder = path.dirname(entry.manifest_path)
    const texts = fs.readdirSync(folder, { recursive: true, withFileTypes: true })
      .filter((file) => file.isFile() && TEXT.test(file.name) && !/\.(rs|c|h|py|toml|json)$/.test(file.name))
      .map((file) => fs.readFileSync(path.join(file.parentPath, file.name), 'utf8').replaceAll('\r\n', '\n').trim())
      .filter(Boolean)
    if (texts.length === 0) {
      const holder = entry.authors.join(', ') || `the ${entry.name} contributors`
      if (/Apache-2\.0/.test(entry.license)) texts.push(apache)
      else if (/\bMIT\b/.test(entry.license)) texts.push(`MIT License\n\nCopyright (c) ${holder}\n\n${mit}`)
      else throw new Error(`${entry.name} has no licence text, and there is none here for ${entry.license}`)
    }
    for (const text of texts) if (!numbers.has(text)) numbers.set(text, numbers.size + 1)
    const used = [...new Set(texts.map((text) => numbers.get(text)))].join(', ')
    return `${entry.name} ${entry.version}\n  Licence: ${entry.license}\n  Source: ${entry.repository ?? `https://crates.io/crates/${entry.name}`}\n  Texts: ${used}\n`
  })
  const rule = '='.repeat(80)
  fs.mkdirSync(path.dirname(path.resolve(output)), { recursive: true })
  fs.writeFileSync(output, [
    `The Strimi program contains these ${crates.length} Rust crates. The numbered texts follow the list.\n`,
    ...index,
    ...[...numbers].map(([text, number]) => `${rule}\nText ${number}\n${rule}\n\n${text}\n`),
  ].join('\n'))
}
console.log(`Crate licences passed: ${crates.length} crates.`)
