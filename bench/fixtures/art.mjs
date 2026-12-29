/**
 * Paints a picture for every made-up title, so that pages can be judged with
 * artwork on them. Every one is computed here: skies, hills, water and windows
 * out of noise. Nothing is downloaded or copied from a film.
 */
import { spawn } from 'node:child_process'
import fs from 'node:fs/promises'
import path from 'node:path'

/** Another number paints everything again. */
const VERSION = 4
const OUT = path.resolve(import.meta.dirname, '../out/art')
const SIZES = { backdrop: [1280, 720], poster: [400, 600], still: [480, 270] }

const hex = (text) => [1, 3, 5].map((at) => parseInt(text.slice(at, at + 2), 16))
const mix = (a, b, t) => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
const clamp = (value, low = 0, high = 1) => Math.min(high, Math.max(low, value))
const smooth = (from, to, value) => {
  const t = clamp((value - from) / (to - from))
  return t * t * (3 - 2 * t)
}
const hash = (x, y, seed) => {
  let h = Math.imul(x, 374761393) ^ Math.imul(y, 668265263) ^ Math.imul(seed, 1274126177)
  h = Math.imul(h ^ (h >>> 13), 1103515245)
  return ((h ^ (h >>> 16)) >>> 0) / 4294967295
}
const noise = (x, y, seed) => {
  const [ix, iy] = [Math.floor(x), Math.floor(y)]
  const [fx, fy] = [smooth(0, 1, x - ix), smooth(0, 1, y - iy)]
  const top = hash(ix, iy, seed) * (1 - fx) + hash(ix + 1, iy, seed) * fx
  const low = hash(ix, iy + 1, seed) * (1 - fx) + hash(ix + 1, iy + 1, seed) * fx
  return top * (1 - fy) + low * fy
}
const cloud = (x, y, seed, octaves = 4) => {
  let [sum, size, all] = [0, 1, 0]
  for (let octave = 0; octave < octaves; octave += 1) {
    sum += noise(x / size, y / size, seed + octave) * size
    all += size
    size /= 2
  }
  return sum / all
}

const stops = (list, t) => {
  const at = clamp(t) * (list.length - 1)
  const from = Math.min(list.length - 2, Math.floor(at))
  return mix(list[from], list[from + 1], at - from)
}

/**
 * One scene. `sky` runs from the top to the horizon, `land` from far to near,
 * and `what` stands in front of it all.
 */
function paint({ seed, sky, land, light, sun, horizon = 0.62, water = false, stars = 0, haze = 0.6, what }, width, height) {
  const [skies, lands, glow] = [sky.map(hex), land.map(hex), hex(light)]
  const aspect = width / height
  const out = Buffer.alloc(width * height * 3)
  const layers = 4
  const ridges = Array.from({ length: layers }, (_, layer) => Array.from({ length: width }, (_, px) => {
    const x = (px / width - 0.5) * aspect
    const rough = 1.4 + layer * 0.9
    return horizon + layer * 0.075 - (cloud(x * rough + 40, layer * 9, seed + layer * 17, 5) - 0.42) * (0.34 - layer * 0.05)
  }))
  const skyAt = (x, y) => {
    let colour = stops(skies, y / horizon)
    const drift = cloud(x * 2.2 + 9, y * 7, seed + 5)
    colour = mix(colour, glow, smooth(0.52, 0.8, drift) * 0.34 * smooth(0, horizon, y))
    const away = Math.hypot(x - sun.x, (y - sun.y) * 1.05)
    colour = mix(colour, glow, Math.exp(-away * 5.2) * 0.75)
    colour = mix(colour, [255, 248, 232], smooth(sun.r + 0.004, sun.r - 0.004, away) * (sun.dim ?? 0.94))
    if (stars > 0) {
      const [cx, cy] = [Math.floor(x * 190), Math.floor(y * 190)]
      const bright = hash(cx, cy, seed + 77)
      if (bright > 1 - stars) colour = mix(colour, [255, 255, 255], (bright - 1 + stars) / stars * 0.85 * smooth(horizon, 0, y))
    }
    return colour
  }
  for (let py = 0; py < height; py += 1) {
    const y = py / height
    for (let px = 0; px < width; px += 1) {
      const x = (px / width - 0.5) * aspect
      let colour
      if (water && y > horizon) {
        const depth = (y - horizon) / (1 - horizon)
        const wave = (noise(x * 26, y * 210, seed + 3) - 0.5) * 0.09 * (0.3 + depth)
        colour = mix(skyAt(x + wave, Math.max(0, horizon - (y - horizon) * 0.9 + wave)), lands.at(-1), 0.36 + depth * 0.5)
        const path = Math.exp(-Math.abs(x - sun.x) * (9 - depth * 5)) * smooth(0.42, 0.75, noise(x * 34, y * 260, seed + 8))
        colour = mix(colour, glow, path * 0.75 * (1 - depth * 0.6))
      } else colour = skyAt(x, y)
      if (!water) {
        for (let layer = 0; layer < layers; layer += 1) {
          const ridge = ridges[layer][px]
          if (y < ridge) continue
          const near = layer / (layers - 1)
          const far = mix(stops(lands, near), glow, (1 - near) * haze * 0.42)
          const shade = 1 - clamp((y - ridge) * 1.6, 0, 0.5) + (noise(x * 60, y * 60, seed + layer) - 0.5) * 0.12
          colour = far.map((value) => value * shade)
        }
      }
      colour = WHAT[what?.kind]?.(colour, x, y, { ...what, seed, glow, horizon, dark: lands.at(-1), sky: skies }) ?? colour
      const edge = 1 - Math.hypot(x / aspect, y - 0.5) ** 2 * 0.62
      const grain = (hash(px, py, seed + 99) - 0.5) * 9
      for (let part = 0; part < 3; part += 1) out[(py * width + px) * 3 + part] = clamp(colour[part] * edge + grain, 0, 255)
    }
  }
  return out
}

const inside = (value, from, to) => value >= from && value <= to
/** What stands in front: each is given the colour behind it, and gives back its own. */
const WHAT = {
  lighthouse(colour, x, y, { x: at, glow, dark, horizon }) {
    const beamY = 0.27
    const reach = (x - at)
    const spread = Math.abs(y - beamY - reach * 0.12)
    let out = mix(colour, glow, Math.exp(-spread / (0.012 + Math.abs(reach) * 0.09)) * 0.55 * Math.exp(-Math.abs(reach) * 1.5))
    const body = 0.02 + (y - beamY) * 0.035
    if (inside(y, beamY + 0.02, horizon + 0.09) && Math.abs(reach) < body) out = mix(dark, glow, Math.floor(y * 14) % 2 ? 0.1 : 0.34 * (reach < 0 ? 1 : 0.55))
    if (inside(y, beamY - 0.02, beamY + 0.02) && Math.abs(reach) < 0.017) out = [255, 246, 220]
    if (inside(y, beamY - 0.045, beamY - 0.02) && Math.abs(reach) < (y - beamY + 0.045) * 0.9) out = dark
    if (y > horizon + 0.05 + Math.abs(reach) ** 1.6 * 1.9 - noise(x * 30, 1, 4) * 0.03) out = dark.map((part) => part * 0.7)
    return out
  },
  city(colour, x, y, { seed, glow, dark, near = 0.5 }) {
    let out = colour
    for (let row = 0; row < 3; row += 1) {
      const wide = 0.05 + row * 0.028
      const cell = Math.floor((x + 9) / wide)
      const top = near + 0.04 + row * 0.11 - hash(cell, row, seed) * (0.3 - row * 0.05)
      if (y < top) continue
      out = mix(dark, glow, 0.2 - row * 0.085)
      const [wx, wy] = [((x + 9) % wide) / wide * (3 + row), (y - top) * (62 - row * 12)]
      const lit = hash(Math.floor(wx) + cell * 7, Math.floor(wy), seed + row) > 0.66
      if (lit && inside(wx % 1, 0.22, 0.74) && inside(wy % 1, 0.25, 0.72) && wy > 0.8) out = mix(glow, [255, 236, 190], hash(cell, Math.floor(wy), 4))
    }
    return out
  },
  trees(colour, x, y, { seed, dark, thick = 0.16, top = 0.3 }) {
    let out = colour
    for (let row = 0; row < 3; row += 1) {
      const wide = thick * (0.45 + row * 0.35)
      const cell = Math.floor((x + 9 + row * 0.07) / wide)
      const middle = (cell + 0.5 + (hash(cell, row, seed) - 0.5) * 0.5) * wide - 9 - row * 0.07
      const tip = top + 0.2 - row * 0.09 + hash(cell, row + 5, seed) * 0.2
      const reach = (y - tip) * (0.17 + row * 0.03) * (0.72 + 0.28 * Math.abs(((y * (52 - row * 12)) % 1) - 0.1))
      if (y > tip && Math.abs(x - middle) < Math.min(reach, wide * 0.62)) out = mix(dark, colour, 0.42 - row * 0.2)
    }
    return out
  },
  train(colour, x, y, { glow, dark, horizon }) {
    const [top, low] = [horizon + 0.03, horizon + 0.12]
    let out = colour
    if (y > low + 0.012) out = mix(dark, colour, 0.12)
    if (inside(y, top, low) && x > -0.62) {
      const car = ((x + 0.62) % 0.3) / 0.3
      out = car < 0.015 ? dark : dark.map((part) => part * 1.6 + 6)
      if (inside(y, top + 0.018, top + 0.052) && inside((car * 7) % 1, 0.18, 0.84)) out = mix(glow, [255, 238, 200], 0.45)
    }
    const from = -0.62
    if (x < from && inside(y, top + 0.03, top + 0.075)) out = mix(out, [255, 246, 220], Math.exp((x - from) * 6) * 0.7)
    return out
  },
  door(colour, x, y, { glow, dark, x: at = 0.12 }) {
    const floor = 0.8 - Math.abs(x) * 0.02
    let out = mix(dark, glow, 0.07 + 0.1 * smooth(0.9, 0, Math.abs(x - at)))
    if ((x + 9) % 0.1 < 0.003) out = out.map((part) => part * 0.7)
    if (y > floor) out = mix(dark, glow, 0.36 * Math.exp(-Math.abs(x - at - (y - floor) * 0.7) * 5) * smooth(1.05, floor, y))
    const wide = 0.115
    if (Math.abs(x - at) < wide + 0.014 && inside(y, 0.2, floor)) out = dark.map((part) => part * 0.5)
    if (inside(x, at - wide, at + wide * 0.3) && inside(y, 0.215, floor)) out = mix(glow, [255, 246, 224], smooth(0.9, 0.2, y) * 0.8)
    const who = Math.hypot((x - at + 0.05) * 1.1, y - 0.42)
    if (who < 0.03 || (inside(y, 0.455, floor) && Math.abs(x - at + 0.05) < 0.028 + smooth(0.45, 0.56, y) * 0.018)) out = dark.map((part) => part * 0.35)
    return out
  },
  ship(colour, x, y, { glow, dark, horizon, x: at = 0 }) {
    const deck = horizon + 0.045
    const [dx, up] = [x - at, deck - y]
    const hull = inside(y, deck - 0.03, deck + 0.02) && Math.abs(dx) < 0.3 - (y - deck + 0.03) * 0.8
    const floors = [[0, 0.055, 0.24], [0.055, 0.1, 0.17], [0.1, 0.14, 0.07]].some(([from, to, wide]) => inside(up - 0.03, from, to) && Math.abs(dx + 0.02) < wide)
    if (!hull && !floors) return mix(colour, glow, inside(y, deck, deck + 0.16) && Math.abs(dx) < 0.26 ? 0.3 * noise(x * 60, y * 180, 5) * smooth(deck + 0.16, deck, y) : 0)
    if (floors && inside(((dx + 9) * 34) % 1, 0.25, 0.75) && inside((up * 44 + 0.18) % 2, 0.5, 1.2)) return mix(glow, [255, 240, 205], 0.5)
    return dark.map((part) => part * (hull ? 0.6 : 1.3))
  },
  dish(colour, x, y, { dark, glow, x: at = 0.1 }) {
    const [dx, dy] = [x - at, y - 0.4]
    const [u, v] = [dx * 0.8 - dy * 0.6, dx * 0.6 + dy * 0.8]
    if (inside(v, u * u * 2.6, 0.075) && Math.abs(u) < 0.19) return mix(dark, glow, 0.16 + 0.5 * smooth(0.12, -0.18, u) * smooth(0.09, 0, v))
    if (Math.abs(u) < 0.005 && inside(v, -0.13, 0.05)) return dark
    if (y > 0.44 && Math.abs(dx - 0.03) < 0.008 + (y - 0.44) * 0.14 && (Math.abs(((y * 16 + dx * 9) % 1) - 0.5) < 0.1 || Math.abs(Math.abs(dx - 0.03) - (0.008 + (y - 0.44) * 0.14)) < 0.006)) return dark
    return colour
  },
}

const jpeg = (pixels, [width, height], file) => new Promise((done, fail) => {
  const child = spawn('ffmpeg', ['-hide_banner', '-loglevel', 'error', '-y', '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-s', `${width}x${height}`,
    '-i', 'pipe:0', '-q:v', '3', '-map_metadata', '-1', file], { stdio: ['pipe', 'inherit', 'inherit'] })
  child.on('error', fail)
  child.on('close', (code) => (code === 0 ? done() : fail(new Error(`ffmpeg ended with ${code}`))))
  child.stdin.end(pixels)
})

const SUN = (x, y, r, dim) => ({ x, y, r, dim })
/** How each title looks. The names are only for finding them here. */
export const SCENES = {
  'harbour-lights': { seed: 11, sky: ['#0b1630', '#1d3a5f', '#c9785a'], land: ['#33465c', '#070d18'], light: '#ffc987', sun: SUN(-0.42, 0.56, 0.035), water: true, horizon: 0.6, what: { kind: 'lighthouse', x: 0.3 } },
  'paper-satellites': { seed: 23, sky: ['#090b22', '#2a2359', '#8a4a86'], land: ['#4a3468', '#0b0716'], light: '#f0a6c8', sun: SUN(-0.36, 0.2, 0.05, 0.8), stars: 0.02, what: { kind: 'dish', x: 0.16 } },
  'the-long-orchard': { seed: 31, sky: ['#e2a765', '#f0bf83', '#ffe1b0'], land: ['#a9773f', '#2a1c0d'], light: '#ffe2a8', sun: SUN(0.24, 0.4, 0.05), haze: 1, what: { kind: 'trees', thick: 0.3, top: 0.46 } },
  'nine-quiet-rooms': { seed: 41, sky: ['#120f16', '#120f16', '#120f16'], land: ['#1f3430', '#101a19'], light: '#ffcf85', sun: SUN(3, 0, 0.01), what: { kind: 'door', x: 0.14 } },
  'salt-and-signal': { seed: 53, sky: ['#2c5364', '#6f98a0', '#e6d9c0'], land: ['#5d7c80', '#12242a'], light: '#fff0cf', sun: SUN(0.1, 0.42, 0.04, 0.8), water: true, horizon: 0.55 },
  'a-map-of-tuesday': { seed: 61, sky: ['#131a3a', '#4b2c5e', '#e2684c'], land: ['#33244a', '#0a0814'], light: '#ffb069', sun: SUN(-0.2, 0.5, 0.07, 0.8), what: { kind: 'city', near: 0.6 } },
  'northbound-slowly': { seed: 71, sky: ['#0a1424', '#23405c', '#8fb0bf'], land: ['#7793a4', '#0c1721'], light: '#ffdf9e', sun: SUN(0.42, 0.24, 0.028, 0.85), stars: 0.008, horizon: 0.6, what: { kind: 'train' } },
  'copper-weather': { seed: 83, sky: ['#3a1a16', '#8f3f22', '#f0a04b'], land: ['#a4532a', '#200b07'], light: '#ffc46b', sun: SUN(0.3, 0.46, 0.08, 0.7), haze: 1 },
  'night-ferry': { seed: 97, sky: ['#050b18', '#0e2a3d', '#2f6b73'], land: ['#17414d', '#030a10'], light: '#ffc27a', sun: SUN(0.5, 0.17, 0.034, 0.9), stars: 0.012, water: true, horizon: 0.58, what: { kind: 'ship', x: -0.06 } },
  'small-hours': { seed: 103, sky: ['#0d0a1e', '#241645', '#5a2a5c'], land: ['#2c1b45', '#080512'], light: '#7fd4e8', sun: SUN(0.34, 0.2, 0.045, 0.75), stars: 0.01, what: { kind: 'city', near: 0.52 } },
  'the-glass-meadow': { seed: 109, sky: ['#7fb0c4', '#bcd6d4', '#f6ecd2'], land: ['#7fa08a', '#1b3227'], light: '#fff6dc', sun: SUN(-0.3, 0.3, 0.045, 0.7), haze: 1.2 },
  'winter-frequency': { seed: 113, sky: ['#0d2033', '#3d6c86', '#cfe3e6'], land: ['#a9c3cd', '#1d3442'], light: '#eaf6f6', sun: SUN(0.2, 0.34, 0.03, 0.8), what: { kind: 'trees', thick: 0.17, top: 0.42 } },
  'red-line-home': { seed: 127, sky: ['#22080d', '#6d1420', '#ee5a3a'], land: ['#54141c', '#120306'], light: '#ffa06a', sun: SUN(0, 0.5, 0.16, 0.6), horizon: 0.66, what: { kind: 'train' } },
  'the-understudy': { seed: 131, sky: ['#12101a', '#12101a', '#12101a'], land: ['#3d1a2a', '#170a12'], light: '#ff9f80', sun: SUN(3, 0, 0.01), what: { kind: 'door', x: -0.18 } },
  'lanterns-over-osei': { seed: 137, sky: ['#0b0d2b', '#2b2a63', '#f08a5d'], land: ['#3a2f63', '#090818'], light: '#ffb45e', sun: SUN(-0.4, 0.3, 0.05, 0.85), stars: 0.01, water: true, horizon: 0.62 },
  'second-summer': { seed: 139, sky: ['#2f7f9b', '#9ccfc6', '#ffe9b8'], land: ['#5aa08c', '#0f3436'], light: '#fff3c9', sun: SUN(0.28, 0.36, 0.055, 0.85), water: true, horizon: 0.57 },
  'the-cartographer': { seed: 149, sky: ['#4a3a2a', '#a98a5e', '#eddcae'], land: ['#a08355', '#2b1e11'], light: '#fff0c4', sun: SUN(-0.1, 0.36, 0.04, 0.6), haze: 1.3 },
  'orbit-of-small-things': { seed: 151, sky: ['#02030c', '#0a1230', '#2b3f7a'], land: ['#27346a', '#04060f'], light: '#b9ccff', sun: SUN(0.22, 0.32, 0.17, 0.55), stars: 0.03, horizon: 0.78 },
}
const file = (name, kind) => path.join(OUT, `${name}-${kind}.jpg`)

/** Paints what is not there yet, and says where the pictures are. */
export async function ensureArt() {
  const mark = path.join(OUT, `v${VERSION}`)
  if (await fs.access(mark).then(() => true, () => false)) return OUT
  await fs.rm(OUT, { recursive: true, force: true })
  await fs.mkdir(OUT, { recursive: true })
  for (const [name, scene] of Object.entries(SCENES)) {
    for (const kind of ['backdrop', 'poster']) await jpeg(paint(scene, ...SIZES[kind]), SIZES[kind], file(name, kind))
  }
  for (const name of ['night-ferry', 'small-hours', 'winter-frequency']) {
    for (let number = 1; number <= 8; number += 1) {
      const scene = SCENES[name]
      const what = number % 3 === 1 ? scene.what : number % 3 === 2 ? undefined : { ...scene.what, x: 0.24 }
      const sun = { ...scene.sun, x: -0.5 + number * 0.13, y: scene.sun.y + (number % 4) * 0.05 }
      await jpeg(paint({ ...scene, seed: scene.seed + number * 7, sun, what, horizon: (scene.horizon ?? 0.62) + (number % 3) * 0.04 }, ...SIZES.still), SIZES.still, file(name, `still-${number}`))
    }
  }
  await fs.writeFile(mark, '')
  return OUT
}

if (process.argv[1] === import.meta.filename) console.log(await ensureArt())
