// Exercise the packaging script without a signing identity or a Mac. JSON files
// stand in for Mach-O load commands. No native library is copied into this test.
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'

const tool = `#!/usr/bin/env node
const fs = require('node:fs')
const { basename } = require('node:path')
const [cmd, ...args] = process.argv.slice(1)
const file = args.at(-1)
const name = basename(cmd)
const write = (file, value) => fs.writeFileSync(file, JSON.stringify(value))
if (name === 'blood') {
  write(file, { refs: [process.cwd() + '/libmpv.2.dylib', '/usr/lib/libSystem.B.dylib'], paths: [] })
  if (process.env.EXTRA) write(require('node:path').resolve(file, '../../Frameworks/extra.dylib'), { refs: [process.env.EXTRA], paths: [] })
} else if (name === 'otool') {
  const {refs, paths} = JSON.parse(fs.readFileSync(file))
  console.log(file + ':')
  if (args[0] === '-L') for (const ref of refs) console.log('  ' + ref + ' (compatibility version 1.0.0, current version 1.0.0)')
  else for (const path of paths) console.log('cmd LC_RPATH\\n cmdsize 48\\n path ' + path + ' (offset 12)')
} else if (name === 'install_name_tool') {
  const image = JSON.parse(fs.readFileSync(file))
  while (args.length > 1) {
    const [op, from] = args.splice(0, 2)
    if (op === '-id') image.refs[0] = from
    else if (op === '-add_rpath') image.paths.push(from)
    else if (op === '-delete_rpath') image.paths = image.paths.filter(p => p !== from)
    else if (op === '-change') image.refs[image.refs.indexOf(from)] = args.shift()
    else throw Error(op)
  }
  if (process.env.LEAK && file.endsWith('libavcodec.dylib')) image.refs.push(process.env.LEAK)
  write(file, image)
} else if (name === 'codesign' || name === 'xcrun') {
  fs.appendFileSync('steps', args.join(' ') + '\\n')
} else if (name === 'hdiutil' && args[0] === 'create') write(file, {})
`

test('package a recursive graph, sign inside out and refuse an external link', t => {
  const dir = mkdtempSync(join(tmpdir(), 'mac package '))
  t.after(() => rmSync(dir, { recursive: true, force: true }))
  mkdirSync(join(dir, 'scripts'))
  for (const name of ['package-macos.sh', 'bundle-macos.mjs']) {
    copyFileSync(join(import.meta.dirname, name), join(dir, 'scripts', name))
  }
  writeFileSync(join(dir, 'THIRD_PARTY_NOTICES.md'), 'Fixture')
  writeFileSync(join(dir, 'uname'), '#!/bin/sh\ncase "$1" in -s) echo Darwin;; -m) echo arm64;; esac\n', { mode: 0o755 })
  writeFileSync(join(dir, 'fake.cjs'), tool, { mode: 0o755 })
  for (const cmd of ['blood', 'otool', 'install_name_tool', 'codesign', 'hdiutil', 'xcrun']) {
    symlinkSync('fake.cjs', join(dir, cmd))
  }
  for (const cmd of ['ditto', 'sips', 'iconutil', 'plutil']) symlinkSync('/usr/bin/true', join(dir, cmd))
  const lib = (name, ...refs) => writeFileSync(join(dir, name), JSON.stringify({ refs: ['/opt/homebrew/lib/' + name, ...refs], paths: ['@loader_path'] }))
  lib('libmpv.2.dylib', '@rpath/libavcodec.dylib', '@loader_path/libutil.dylib')
  lib('libavcodec.dylib', '@loader_path/libutil.dylib')
  lib('libutil.dylib', '/usr/lib/libSystem.B.dylib', '@rpath/libavcodec.dylib')
  const run = (args, fault = {}) => spawnSync('sh', ['scripts/package-macos.sh', ...args], {
    cwd: dir, encoding: 'utf8', env: { ...process.env, TMPDIR: dir, PATH: dir + ':' + process.env.PATH,
      MACOSX_DEPLOYMENT_TARGET: '15.0', STRIMI_DESKTOP_BUILD: '1', ...fault },
  })
  const read = name => readFileSync(join(dir, name), 'utf8')
  const built = run(['--sign', 'Developer ID Application: Test', '--notarize-profile', 'test'])
  assert.equal(built.status, 0, built.stderr)
  const app = 'artifacts/macos/Strimi.app/Contents/'
  assert.deepEqual(JSON.parse(read(app + 'MacOS/strimi')).refs,
    ['@executable_path/../Frameworks/libmpv.2.dylib', '/usr/lib/libSystem.B.dylib'])
  assert.deepEqual(JSON.parse(read(app + 'Frameworks/libmpv.2.dylib')).refs,
    ['@rpath/libmpv.2.dylib', '@loader_path/libavcodec.dylib', '@loader_path/libutil.dylib'])
  assert.match(read('steps'), /--options runtime.*libutil\.dylib\n.*libavcodec\.dylib\n.*libmpv\.2\.dylib\n.*Strimi\.app\n/)
  assert.equal(read('steps').match(/notarytool submit/g).length, 2)
  writeFileSync(join(dir, 'steps'), '')
  const refused = run(['--no-dmg'], { LEAK: '/Users/test/liboutside.dylib' })
  assert.notEqual(refused.status, 0)
  assert.match(refused.stderr, /Unbundled library/)
  const extra = run(['--no-dmg'], { EXTRA: '/usr/local/lib/liboutside.dylib' })
  assert.notEqual(extra.status, 0)
  assert.match(extra.stderr, /external library reference in extra.dylib/)
  assert.equal(read('steps'), '')
  const adhoc = run(['--no-dmg'])
  assert.equal(adhoc.status, 0, adhoc.stderr)
  assert.match(read('steps'), /--sign - .*Strimi\.app\n/)
  assert.doesNotMatch(read('steps'), /notarytool|--options runtime/)
  rmSync(join(dir, 'libutil.dylib'))
  const missing = run(['--no-dmg'])
  assert.notEqual(missing.status, 0)
  assert.match(missing.stderr, /Cannot resolve @loader_path\/libutil/)
})
