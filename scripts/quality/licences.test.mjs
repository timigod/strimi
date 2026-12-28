import assert from 'node:assert/strict'
import { test } from 'node:test'
import { freeOfCopyleft } from './licences.mjs'

test('a choice that leaves out copyleft is fine', () => {
  for (const expression of [
    'MIT', 'MIT OR Apache-2.0', 'MIT/Apache-2.0', 'MIT OR Apache-2.0 OR LGPL-2.1-or-later', '(MIT OR GPL-3.0)',
    'Apache-2.0 WITH LLVM-exception', '(MIT OR Apache-2.0) AND Unicode-3.0', 'LGPL-3.0 OR (GPL-2.0 AND MIT) OR ISC',
    'MPL-2.0', 'CC0-1.0', 'BlueOak-1.0.0',
  ]) assert.equal(freeOfCopyleft(expression), true, expression)
})

test('anything that has to be met under copyleft is refused', () => {
  for (const expression of [
    'GPL-3.0', 'GPL-2.0-only', 'LGPL-2.1-or-later', 'AGPL-3.0-only', 'GPLv3', 'LGPL', 'gpl-3.0', 'GPL-2.0+',
    'MIT AND LGPL-2.1-or-later', '(MIT OR Apache-2.0) AND LGPL-2.1', 'GPL-2.0 WITH Classpath-exception-2.0',
    'GPL-3.0 OR AGPL-3.0', 'LGPL-2.1 OR (MIT AND GPL-2.0)',
  ]) assert.equal(freeOfCopyleft(expression), false, expression)
})

test('what cannot be read is refused', () => {
  for (const expression of ['', 'SEE LICENSE IN LICENSE.md', 'UNLICENSED', 'LicenseRef-Own', 'MIT OR', '(MIT', 'MIT Apache-2.0', 'OR MIT', 'MIT)']) {
    assert.equal(freeOfCopyleft(expression), false, expression)
  }
})
