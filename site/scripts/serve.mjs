/** Serves dist/ the way the static host does, headers included. `node scripts/serve.mjs` keeps it open to look at. */
import { readFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import { extname, join, normalize, resolve } from 'node:path'

const TYPES = {
  '.css': 'text/css', '.html': 'text/html; charset=utf-8', '.js': 'text/javascript', '.md': 'text/markdown; charset=utf-8', '.png': 'image/png',
  '.svg': 'image/svg+xml', '.txt': 'text/plain; charset=utf-8', '.webp': 'image/webp', '.woff2': 'font/woff2', '.xml': 'application/xml',
}

/** `_headers` as a list of paths and what each one adds. */
export function rules(text) {
  const found = []
  for (const line of text.split('\n')) {
    if (/^\S/.test(line)) found.push({ path: line.trim(), headers: [] })
    else if (line.trim()) found.at(-1).headers.push([line.slice(0, line.indexOf(':')).trim(), line.slice(line.indexOf(':') + 1).trim()])
  }
  return found
}

export async function serve(folder, port = 0) {
  const known = rules(await readFile(join(folder, '_headers'), 'utf8'))
  const server = createServer(async (request, response) => {
    const path = normalize(decodeURIComponent(new URL(request.url, 'http://x').pathname))
    try {
      if (path === '/_headers') throw new Error('Not a page')
      const file = join(folder, path === '/install' ? 'install/index.html' : path.endsWith('/') ? `${path}index.html` : path)
      const body = await readFile(file)
      response.setHeader('Content-Type', TYPES[extname(file)] ?? 'application/octet-stream')
      for (const rule of known) {
        const fits = rule.path.endsWith('*') ? path.startsWith(rule.path.slice(0, -1)) : path === rule.path
        if (fits) for (const [name, value] of rule.headers) response.setHeader(name, value)
      }
      response.end(body)
    } catch {
      response.writeHead(404).end()
    }
  })
  await new Promise((done) => server.listen(port, '127.0.0.1', done))
  return {
    url: `http://localhost:${server.address().port}`,
    close: () => new Promise((done) => {
      server.close(done)
      server.closeAllConnections()
    }),
  }
}

if (process.argv[1] === import.meta.filename) console.log((await serve(resolve(import.meta.dirname, '../dist'), Number(process.env.PORT ?? 8641))).url)
