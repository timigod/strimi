#!/usr/bin/env node
/**
 * Makes the media every check plays. Nothing here is downloaded or copied from
 * a film: the picture is a moving gradient and the sound is a quiet tone. The
 * letters are DejaVu Sans, from this machine.
 *
 *   node bench/fixtures/generate.mjs           make them, and compare with manifest.json
 *   node bench/fixtures/generate.mjs --write   make them, and record new hashes
 */
import { execFile } from 'node:child_process'
import { createHash } from 'node:crypto'
import fs from 'node:fs/promises'
import path from 'node:path'
import { promisify } from 'node:util'
import { renameFont } from './font.mjs'

const run = promisify(execFile)
const HERE = import.meta.dirname
export const OUT = path.join(HERE, 'out')
const MANIFEST = path.join(HERE, 'manifest.json')
const SECONDS = 24

const picture = (size) => `gradients=size=${size}:rate=24:duration=${SECONDS}:seed=7:speed=0.012:nb_colors=4:`
  + 'c0=0x0a0f24:c1=0x3a2350:c2=0xb4583c:c3=0x142a48:x0=0:y0=0:x1=640:y1=360'
const SOUND = `sine=frequency=196:sample_rate=48000:duration=${SECONDS},volume=0.05`
/** Stands in for a picture subtitle the media server has drawn into the video. */
const burned = (font) => `drawtext=fontfile='${font}':text='The harbour is quiet tonight.':fontsize=28:`
  + 'fontcolor=0xffe000:borderw=2:bordercolor=black:x=(w-text_w)/2:y=h-64'

async function findFont() {
  const { stdout } = await run('fc-match', ['-f', '%{file}', 'DejaVu Sans:bold'])
  if (!/DejaVuSans-Bold/.test(stdout)) throw new Error(`The test media needs the DejaVu Sans font. This machine offered ${stdout}`)
  return stdout
}

const hls = async (name, size, bitrate, filter) => {
  const dir = path.join(OUT, name)
  await fs.mkdir(dir, { recursive: true })
  await run('ffmpeg', [
    '-hide_banner', '-loglevel', 'error', '-y',
    '-f', 'lavfi', '-i', picture(size), '-f', 'lavfi', '-i', SOUND,
    '-vf', [filter, 'format=yuv420p'].filter(Boolean).join(','),
    '-c:v', 'libx264', '-profile:v', 'main', '-preset', 'veryfast', '-b:v', bitrate, '-threads', '1',
    '-x264-params', 'keyint=48:min-keyint=48:scenecut=0',
    '-c:a', 'aac', '-b:a', '64k', '-ac', '2', '-shortest',
    '-map_metadata', '-1', '-flags:v', '+bitexact', '-flags:a', '+bitexact', '-fflags', '+bitexact',
    '-f', 'hls', '-hls_time', '2', '-hls_playlist_type', 'vod',
    '-hls_segment_filename', path.join(dir, '%d.ts'), path.join(dir, 'main.m3u8'),
  ])
}

const tiles = () => run('ffmpeg', [
  '-hide_banner', '-loglevel', 'error', '-y', '-f', 'lavfi', '-i', picture('640x360'),
  '-vf', 'fps=1/2,scale=160:90,tile=4x3', '-frames:v', '1', '-q:v', '4', '-threads', '1',
  '-map_metadata', '-1', '-flags:v', '+bitexact', '-fflags', '+bitexact', path.join(OUT, 'tiles.jpg'),
])

const CAPTIONS = `WEBVTT

00:00:00.500 --> 00:00:06.000
The harbour is quiet tonight.

00:00:06.500 --> 00:00:12.000
<i>Too quiet,</i> if you ask me.

00:00:12.500 --> 00:00:23.500
Then nobody ask.
`

const STYLED = `[Script Info]
ScriptType: v4.00+
PlayResX: 640
PlayResY: 360
ScaledBorderAndShadow: yes

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Sign,Strimi Sign,44,&H00FFE37F,&H00FFE37F,&H00101010,&H80000000,-1,0,0,0,100,100,0,0,1,2,1,8,20,20,30,1
Style: Speech,Liberation Sans,26,&H00DFE6E8,&H00DFE6E8,&H00101010,&H80000000,0,1,0,0,100,100,0,0,1,2,1,2,20,20,28,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.20,0:00:23.80,Sign,,0,0,0,,HARBOUR SIGN
Dialogue: 0,0:00:00.50,0:00:23.50,Speech,,0,0,0,,The harbour is quiet tonight.
`

async function files(dir, prefix = '') {
  const entries = await fs.readdir(path.join(dir, prefix), { withFileTypes: true })
  const nested = entries.map((entry) => {
    const name = path.posix.join(prefix, entry.name)
    return entry.isDirectory() ? files(dir, name) : [name]
  })
  return (await Promise.all(nested)).flat().sort()
}

export async function generate({ write = false } = {}) {
  await fs.rm(OUT, { recursive: true, force: true })
  await fs.mkdir(OUT, { recursive: true })
  const font = await findFont()
  await Promise.all([
    hls('high', '640x360', '900k'),
    hls('low', '320x180', '200k'),
    hls('burned', '640x360', '900k', burned(font)),
    tiles(),
    fs.writeFile(path.join(OUT, 'captions.vtt'), CAPTIONS),
    fs.writeFile(path.join(OUT, 'styled.ass'), STYLED),
    fs.readFile(font).then((file) => fs.writeFile(path.join(OUT, 'sign.ttf'), renameFont(file, 'Strimi Sign', 'Bold'))),
  ])
  const version = (await run('ffmpeg', ['-hide_banner', '-version'])).stdout.split('\n')[0].split(' ')[2]
  const hashes = {}
  for (const name of await files(OUT)) {
    hashes[name] = createHash('sha256').update(await fs.readFile(path.join(OUT, name))).digest('hex')
  }
  const made = { ffmpeg: version, seconds: SECONDS, sha256: hashes }
  if (write) {
    await fs.writeFile(MANIFEST, `${JSON.stringify(made, null, 2)}\n`)
    return { made, same: true, comparable: true, differing: [] }
  }
  const known = JSON.parse(await fs.readFile(MANIFEST, 'utf8'))
  const names = new Set([...Object.keys(known.sha256), ...Object.keys(hashes)])
  const differing = [...names].filter((name) => known.sha256[name] !== hashes[name])
  // Another ffmpeg encodes the same picture to other bytes, and another system
  // can have another release of the font. Neither is a fault.
  const comparable = known.ffmpeg === version
  const encoded = (name) => /\.(ts|jpg|ttf)$/.test(name)
  const wrong = comparable ? differing : differing.filter((name) => !encoded(name))
  return { made, same: wrong.length === 0, comparable, differing }
}

export async function ensureFixtures() {
  try {
    await fs.access(path.join(OUT, 'sign.ttf'))
    await fs.access(path.join(OUT, 'tiles.jpg'))
  } catch {
    await generate()
  }
  return OUT
}

if (process.argv[1] === import.meta.filename) {
  const result = await generate({ write: process.argv.includes('--write') })
  const count = Object.keys(result.made.sha256).length
  if (!result.same) {
    console.error(`These fixtures are not what manifest.json records:\n  ${result.differing.join('\n  ')}`)
    process.exit(1)
  }
  const note = result.comparable ? '' : ' Encoded files were not compared: this is another ffmpeg.'
  console.log(`${count} fixtures match manifest.json.${note}`)
}
