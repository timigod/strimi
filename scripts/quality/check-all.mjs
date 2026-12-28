#!/usr/bin/env node
/** Everything that needs no browser. Independent checks run side by side. */
import { spawn } from 'node:child_process'
import path from 'node:path'

const ROOT = path.resolve(import.meta.dirname, '../..')

function run(name, command, args) {
  return new Promise((done) => {
    const started = performance.now()
    const child = spawn(command, args, { cwd: ROOT, stdio: ['ignore', 'pipe', 'pipe'] })
    let output = ''
    child.stdout.on('data', (chunk) => (output += chunk))
    child.stderr.on('data', (chunk) => (output += chunk))
    child.on('close', (code) => {
      const seconds = ((performance.now() - started) / 1000).toFixed(1)
      console.log(`${code === 0 ? 'pass' : 'FAIL'}  ${name} (${seconds}s)`)
      if (code !== 0) console.log(output)
      else console.log(output.trim().split('\n').at(-1)?.replace(/^/, '      '))
      done(code === 0)
    })
  })
}

const script = (name) => ['node', [`scripts/quality/${name}.mjs`]]
const results = await Promise.all([
  run('types: core', 'npx', ['tsc', '-p', 'packages/core']),
  run('types: web', 'npx', ['tsc', '-p', 'apps/web']),
  run('unit tests', 'npx', ['vitest', 'run', '--root', 'packages/core', '--coverage']),
  run('attribution and dashes', ...script('check-no-attribution')),
  run('copy', ...script('check-copy')),
  run('licence rules', 'node', ['--test', 'scripts/quality/licences.test.mjs']),
  run('build', 'npm', ['run', 'build']).then(async (built) => built && (await Promise.all([
    run('bundle budget', ...script('check-bundle-budget')),
    run('licences', ...script('check-licences')),
  ])).every(Boolean)),
])
process.exit(results.every(Boolean) ? 0 : 1)
