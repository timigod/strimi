import { readFileSync, readdirSync } from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import { defineConfig } from 'vite'
import type { Plugin } from 'vite'
import solid from 'vite-plugin-solid'

const SERVER = process.env['STRIMI_DEV_SERVER'] ?? 'http://127.0.0.1:8640'

/**
 * Puts the subtitle renderer at fixed addresses under /wasm. The renderer is
 * LGPL, and a fixed address is what lets people swap in a build of their own.
 */
function subtitleRenderer(): Plugin {
  const dist = path.dirname(createRequire(import.meta.url).resolve('jassub'))
  const files = {
    'wasm/jassub-worker.wasm': 'wasm/jassub-worker.wasm',
    'wasm/jassub-worker.js': 'wasm/jassub-worker.js',
    'wasm/liberation-sans.woff2': 'default.woff2',
  }
  return {
    name: 'strimi-subtitle-renderer',
    enforce: 'pre',
    transform(code, id) {
      if (!id.split('?')[0]?.endsWith('/jassub/dist/jassub.js')) return null
      // Every address is passed in, so the built-in ones would only add copies.
      return code.replace(/new URL\('\.\/(?:wasm\/[\w.-]+|default\.woff2)', import\.meta\.url\)\.href/g, "''")
    },
    generateBundle() {
      for (const [fileName, source] of Object.entries(files)) {
        this.emitFile({ type: 'asset', fileName, source: readFileSync(path.join(dist, source)) })
      }
    },
  }
}

const REPOSITORY = path.join(import.meta.dirname, '../..')
/** The renderer is the one package whose terms differ from these. Its licences are listed in THIRD_PARTY_NOTICES.md. */
const ALLOWED = new Set(['MIT', 'Apache-2.0', 'ISC', 'BSD-2-Clause', 'BSD-3-Clause'])

/**
 * Writes the licences of every package that ends up in the app, and stops the
 * build when one of them does not fit this project's own licence.
 */
function notices(): Plugin {
  return {
    name: 'strimi-notices',
    generateBundle(_, bundle) {
      const folders = new Set<string>()
      const modules = Object.values(bundle).flatMap((file) => (file.type === 'chunk' ? Object.entries(file.modules) : []))
      for (const [id, { renderedLength }] of modules) {
        if (renderedLength === 0) continue
        const folder = /^\0?(.*\/node_modules\/(?:@[^/]+\/)?[^/]+)\//.exec(id)?.[1]
        if (folder) folders.add(folder)
      }
      const parts = [readFileSync(path.join(REPOSITORY, 'THIRD_PARTY_NOTICES.md'), 'utf8')]
      for (const folder of [...folders].sort()) {
        const { name, version, license, author } = JSON.parse(readFileSync(path.join(folder, 'package.json'), 'utf8')) as Record<string, string | { name: string }>
        if (name !== 'jassub' && !ALLOWED.has(String(license))) this.error(`${name} is licensed as ${license}, which cannot ship in the app`)
        const texts = readdirSync(folder).filter((file) => /^(licen[cs]e|copying|notice)/i.test(file))
          .map((file) => readFileSync(path.join(folder, file), 'utf8').trim())
        if (texts.length === 0 && license === 'Apache-2.0') texts.push(readFileSync(path.join(REPOSITORY, 'LICENSE-APACHE'), 'utf8').trim())
        if (texts.length === 0 && license === 'MIT') {
          const holder = (typeof author === 'object' ? author.name : author) ?? `the ${name} contributors`
          texts.push(readFileSync(path.join(REPOSITORY, 'LICENSE-MIT'), 'utf8').replace(/^Copyright.*$/m, `Copyright (c) ${holder}`).trim())
        }
        if (texts.length === 0) this.error(`${name} has no licence text to pass on`)
        parts.push(`${name} ${version} (${license})\n\n${texts.join('\n\n')}\n`)
      }
      for (const file of ['LGPL-2.1.txt', 'FTL.txt', 'OFL-1.1.txt']) parts.push(readFileSync(path.join(REPOSITORY, 'licenses', file), 'utf8'))
      this.emitFile({ type: 'asset', fileName: 'third-party-notices.txt', source: parts.join(`\n${'='.repeat(80)}\n\n`) })
    },
  }
}

export default defineConfig({
  plugins: [subtitleRenderer(), solid(), notices()],
  resolve: {
    alias: {
      'lfa-ponyfill': path.join(import.meta.dirname, 'src/theatre/no-remote-fonts.ts'),
      'rvfc-polyfill': path.join(import.meta.dirname, 'src/theatre/native-frames.ts'),
    },
  },
  build: { target: 'es2023', modulePreload: { polyfill: false }, assetsInlineLimit: 0, chunkSizeWarningLimit: 700 },
  worker: { format: 'es', plugins: () => [] },
  server: { proxy: { '/api': SERVER, '/stream': SERVER, '/wasm': SERVER } },
})
