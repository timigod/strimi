#!/usr/bin/env node
/** Keeps the names of other software out of what people read in the app. */
import fs from 'node:fs'
import path from 'node:path'

const ROOT = path.resolve(import.meta.dirname, '../..')
const BACKENDS = /\b(?:jellyfin|emby|plex|sonarr|radarr|seerr|overseerr|jellyseerr|prowlarr|sabnzbd|maintainerr|bazarr|torbox)\b/i

const listed = (dir) => fs.readdirSync(path.join(ROOT, dir), { recursive: true, withFileTypes: true })
  .filter((entry) => entry.isFile() && /\.(tsx?|css|html|webmanifest|json|svg)$/.test(entry.name))
  .map((entry) => path.join(entry.parentPath, entry.name))
const files = [...listed('apps/web/src'), ...listed('apps/web/public'), path.join(ROOT, 'apps/web/index.html')]

const found = files.flatMap((file) => fs.readFileSync(file, 'utf8').split('\n').flatMap((line, index) =>
  BACKENDS.test(line) ? [`${path.relative(ROOT, file)}:${index + 1}`] : []))
if (found.length > 0) {
  console.error(`The app names other software:\n  ${found.join('\n  ')}`)
  process.exit(1)
}
console.log(`Copy check passed: ${files.length} files.`)
