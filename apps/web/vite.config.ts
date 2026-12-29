import { readFileSync, readdirSync } from 'node:fs'
import path from 'node:path'
import { defineConfig } from 'vite'
import type { Plugin } from 'vite'
import solid from 'vite-plugin-solid'

const SERVER = process.env['STRIMI_DEV_SERVER'] ?? 'http://127.0.0.1:8640'

const REPOSITORY = path.join(import.meta.dirname, '../..')
const ALLOWED = new Set(['MIT', 'Apache-2.0', 'ISC', 'BSD-2-Clause', 'BSD-3-Clause'])

// Follow actual chunk edges, even when a shared chunk has an unrelated name.
function shellGraph(): Plugin {
  return {
    name: 'strimi-shell-graph',
    enforce: 'post',
    generateBundle(_, bundle) {
      const graph = Object.fromEntries(Object.values(bundle).flatMap((chunk) => {
        if (chunk.type !== 'chunk') return []
        const player = Object.entries(chunk.modules).some(([id, module]) =>
          module.renderedLength > 0 && /\/(?:theatre\/(?!theatre-host\.tsx)|node_modules\/hls\.js\/|core\/src\/(?:abr|ass|font-names|up-next)\.ts)/.test(id))
        const imports = [...chunk.imports, ...(chunk.viteMetadata?.importedCss ?? [])]
        const signIn = Object.keys(chunk.modules).some((id) => id.endsWith('/pages/sign-in.tsx'))
        return [[chunk.fileName, { imports, player, signIn }]]
      }))
      this.emitFile({ type: 'asset', fileName: 'bundle-modules.json', source: JSON.stringify(graph) })
    },
  }
}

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
        if (!ALLOWED.has(String(license))) this.error(`${name} is licensed as ${license}, which cannot ship in the app`)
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
      this.emitFile({ type: 'asset', fileName: 'third-party-notices.txt', source: parts.join(`\n${'='.repeat(80)}\n\n`) })
    },
  }
}

export default defineConfig({
  plugins: [solid(), notices(), shellGraph()],
  build: { target: 'es2023', modulePreload: { polyfill: false }, assetsInlineLimit: 0, chunkSizeWarningLimit: 700 },
  server: { proxy: { '/api': SERVER, '/stream': SERVER } },
})
