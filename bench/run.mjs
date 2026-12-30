#!/usr/bin/env node
/**
 * Runs every suite against the release program and the app built into it, and
 * records what was measured in bench/baselines/scorecard.json.
 *
 * The suites take turns: one running beside another would spoil its timings.
 */
import { spawn } from 'node:child_process'
import fs from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import { measureBundle, SHELL_BUDGET } from '../scripts/quality/check-bundle-budget.mjs'

const HERE = import.meta.dirname
const SUITES = ['server', 'caddy', 'browser']

if (process.env.STRIMI_WEB_DIR) {
  console.error('Unset STRIMI_WEB_DIR. The scorecard is for the app built into the program.')
  process.exit(1)
}

const run = (script) => new Promise((done) => {
  spawn(process.execPath, [path.join(HERE, script)], { stdio: 'inherit' }).on('close', (code) => done(code === 0))
})

let passed = await run('fixtures/generate.mjs')
// A fresh checkout or a renamed title needs new artwork before the timed suites.
if (!await run('fixtures/art.mjs')) process.exit(1)
const results = {}
for (const suite of SUITES) {
  await fs.rm(path.join(HERE, 'out', `${suite}.json`), { force: true })
  passed = await run(`${suite}/run.mjs`) && passed
  results[suite] = JSON.parse(await fs.readFile(path.join(HERE, 'out', `${suite}.json`), 'utf8'))
}

const { shell, lazy, total } = measureBundle()
const plain = (files) => Object.fromEntries(Object.entries(files).map(([file, bytes]) => [file.replace(/-[\w-]{8}(?=\.\w+$)/, ''), bytes]))
const scorecard = {
  measuredOn: { date: new Date().toISOString().slice(0, 10), system: `${os.platform()} ${os.arch()}`, processor: os.cpus()[0]?.model.trim(), threads: os.cpus().length, node: process.version },
  checks: Object.fromEntries(SUITES.map((suite) => [suite, { passed: results[suite].passed, failed: results[suite].failed }])),
  shellGzipBytes: { total, budget: SHELL_BUDGET, files: plain(shell) },
  laterGzipBytes: plain(lazy),
  ...Object.fromEntries(SUITES.map((suite) => [suite, results[suite].measured])),
}
if (!passed) {
  console.error('Something failed, so the scorecard was left as it was.')
  process.exit(1)
}
await fs.mkdir(path.join(HERE, 'baselines'), { recursive: true })
await fs.writeFile(path.join(HERE, 'baselines/scorecard.json'), `${JSON.stringify(scorecard, null, 2)}\n`)
console.log('Everything passed. Wrote bench/baselines/scorecard.json')
process.exit(0)
