#!/usr/bin/env node
/**
 * Two rules for every tracked file and every commit reachable from HEAD:
 * no automated credit, and no em or en dashes.
 */
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'

const ROOT = path.resolve(import.meta.dirname, '../..')

const TOOLS = 'claude|anthropic|codex|openai|chatgpt|gemini|antigravity|deepmind|cursor|copilot|opencode|grok|composer'
const TRAILERS = 'co-authored-by|signed-off-by|authored-by|committed-by|reviewed-by|helped-by|assisted-by'

const FORBIDDEN = [
  /co[\s_-]*authored[\s_-]*by\s*:/i,
  new RegExp(`(?:${TRAILERS})\\s*:.*(?:${TOOLS}|coding\\s+agent|ai\\s+assistant|\\[bot\\])`, 'i'),
  /[\w.+-]*@(?:anthropic|openai|cursor)\.com|copilot@github\.com/i,
  new RegExp(`(?:generated|written|built|made|created|authored|assisted|powered)\\s+(?:with|by)\\s+.{0,40}\\b(?:${TOOLS}|ai|llm|agents?)\\b`, 'i'),
  /\u{1F916}\s*generated/iu,
]
/** A file may name a tool only in the two places that exist to refuse it. */
const NAMES = new RegExp(`\\b(?:${TOOLS.replace('|cursor', '').replace('|composer', '')})\\b`, 'i')
const DASHES = /[\u2013\u2014]/

const RULE_FILES = new Set([
  '.githooks/commit-msg',
  '.githooks/commit-policy.mjs',
  'scripts/quality/check-no-attribution.mjs',
])

const git = (...args) => execFileSync('git', ['-C', ROOT, ...args], { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 })
const violations = []

const hasCommits = (() => {
  try {
    return Boolean(git('rev-parse', '--verify', '--quiet', 'HEAD').trim())
  } catch {
    return false
  }
})()
const log = hasCommits ? git('log', 'HEAD', '--format=%H%x1f%an <%ae>%x1f%cn <%ce>%x1f%B%x1e') : ''
const commits = log.split('\x1e').map((entry) => entry.trim()).filter(Boolean)
for (const entry of commits) {
  const [sha, ...rest] = entry.split('\x1f')
  const text = rest.join('\n').normalize('NFKC')
  if ([...FORBIDDEN, NAMES].some((rule) => rule.test(text))) violations.push(`commit ${sha.slice(0, 12)}: automated credit`)
  if (DASHES.test(rest.join('\n'))) violations.push(`commit ${sha.slice(0, 12)}: em or en dash`)
}

// New files count before they are committed, so a problem shows up early.
const files = git('ls-files', '-z', '--cached', '--others', '--exclude-standard').split('\0').filter(Boolean)
let checked = 0
for (const file of files) {
  if (RULE_FILES.has(file)) continue
  const full = path.join(ROOT, file)
  if (!fs.existsSync(full)) continue
  const bytes = fs.readFileSync(full)
  if (bytes.includes(0)) continue
  checked += 1
  for (const [index, line] of bytes.toString('utf8').split('\n').entries()) {
    if (DASHES.test(line)) violations.push(`${file}:${index + 1}: em or en dash`)
    if (FORBIDDEN.some((rule) => rule.test(line))) violations.push(`${file}:${index + 1}: automated credit`)
    else if (NAMES.test(line) && !file.endsWith('package-lock.json')) violations.push(`${file}:${index + 1}: names a tool`)
  }
}

if (violations.length > 0) {
  console.error(`Attribution and dash check failed:\n  ${violations.join('\n  ')}`)
  process.exit(1)
}
console.log(`Attribution and dash check passed: ${checked} text files, ${commits.length} commits.`)
