/**
 * Makes dist/, ready for a static host. The page's words go into its HTML, the
 * addresses into the text files, and the licenses beside them.
 */
import { guide } from './guide.mjs'
import { build } from 'esbuild'
import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { basename, join, resolve } from 'node:path'

const root = resolve(import.meta.dirname, '..')
const dist = join(root, 'dist')
const read = (...path) => readFileSync(join(root, ...path), 'utf8')
const setting = (name, usual) => (process.env[name] || usual).replace(/\/+$/, '')

const SITE = setting('VITE_SITE_URL', 'https://strimi.org')
const REPO = setting('VITE_REPO_URL', 'https://github.com/timigod/strimi')
const IMAGE = setting('VITE_IMAGE', 'ghcr.io/timigod/strimi')
const fill = (text) => text.replaceAll('{{SITE}}', SITE).replaceAll('{{REPO}}', REPO).replaceAll('{{IMAGE}}', IMAGE)

const { shellGzipBytes, server: measured } = JSON.parse(read('../bench/baselines/scorecard.json'))
const MEASURED = {
  binaryMiB: measured.binaryMiB.toFixed(1),
  idleMiB: measured.idleRssMiB.toFixed(1),
  startMs: measured.coldStartMs.median.toFixed(0),
  shellKiB: (shellGzipBytes.total / 1024).toFixed(1),
}

const installation = guide(fill(read('public', 'install.md')))
const shared = {
  absWorkingDir: root,
  bundle: true,
  format: 'esm',
  jsx: 'automatic',
  jsxImportSource: 'preact',
  publicPath: '/assets',
  assetNames: '[name]-[hash]',
  loader: { '.webp': 'file', '.woff2': 'file' },
  define: { __SETUP__: JSON.stringify(installation.commands), __SITE__: JSON.stringify(SITE), __REPO__: JSON.stringify(REPO), __IMAGE__: JSON.stringify(IMAGE), __MEASURED__: JSON.stringify(MEASURED) },
  logLevel: 'warning',
}

rmSync(dist, { recursive: true, force: true })
cpSync(join(root, 'public'), dist, { recursive: true })

const [browser, server] = await Promise.all([
  build({ ...shared, entryPoints: ['src/main.tsx'], outdir: 'dist/assets', entryNames: '[name]-[hash]', minify: true, target: ['es2022', 'safari16.4'], metafile: true }),
  build({ ...shared, entryPoints: ['src/server.tsx'], outdir: 'dist/assets', platform: 'node', write: false }),
])
const made = Object.keys(browser.metafile.outputs)
const asset = (pattern) => {
  const found = made.filter((file) => pattern.test(basename(file)))
  if (found.length !== 1) throw new Error(`Expected one file like ${pattern}, found ${found.length}`)
  return `/assets/${basename(found[0])}`
}

const code = server.outputFiles.find((file) => file.path.endsWith('.js')).text
const { render } = await import(`data:text/javascript;base64,${Buffer.from(code).toString('base64')}`)
const parts = { '<!--font-->': asset(/^archivo-.*\.woff2$/), '<!--css-->': asset(/^main-.*\.css$/), '<!--js-->': asset(/^main-.*\.js$/), '<!--app-->': render() }
let page = fill(read('src/index.html'))
for (const [place, value] of Object.entries(parts)) {
  if (!page.includes(place)) throw new Error(`index.html has lost its place for ${place}`)
  page = page.replace(place, () => value)
}
writeFileSync(join(dist, 'index.html'), page)
for (const file of ['install.md', 'llms.txt', 'robots.txt', 'sitemap.xml']) writeFileSync(join(dist, file), fill(read('public', file)))

mkdirSync(join(dist, 'install'))
const instructions = fill(read('src/install.html'))
  .replace('<!--font-->', parts['<!--font-->'])
  .replace('<!--css-->', parts['<!--css-->'])
  .replace('<!--contents-->', () => installation.contents)
  .replace('<!--guide-->', () => installation.html)
writeFileSync(join(dist, 'install/index.html'), instructions)

const licenses = [
  ['Strimi, this page and the pictures on it', read('../LICENSE-MIT')],
  ['Preact', read('node_modules/preact/LICENSE')],
  ['Archivo, the typeface', read('src/fonts/archivo-LICENSE.txt')],
]
writeFileSync(join(dist, 'licenses.txt'), licenses.map(([name, text]) => `${name}\n${'='.repeat(name.length)}\n\n${text.trim()}\n`).join('\n\n'))
console.log(`Page finished in dist/ for ${SITE}`)
