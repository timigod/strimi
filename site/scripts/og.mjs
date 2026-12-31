/** Draws public/og.png, the picture that stands for this page wherever its address is shared. */
import { chromium } from 'playwright'
import { readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'

const root = resolve(import.meta.dirname, '..')
const data = (type, path) => `data:${type};base64,${readFileSync(join(root, path)).toString('base64')}`
const art = (name) => data('image/webp', `src/art/${name}.webp`)
const POSTERS = ['harbor-lights', 'winter-frequency', 'copper-weather', 'the-glass-meadow', 'paper-satellites', 'lanterns-over-osei']

const page = `<!doctype html><meta charset="utf-8"><style>
@font-face { font-family: Archivo; src: url(${data('font/woff2', 'src/fonts/archivo.woff2')}); font-weight: 100 900; font-stretch: 62% 125%; }
* { box-sizing: border-box; margin: 0; }
body { position: relative; width: 1200px; height: 630px; overflow: hidden; background: #000; color: #f3f0ea; font-family: Archivo; -webkit-font-smoothing: antialiased; }
.spill { position: absolute; left: 330px; top: -170px; width: 1130px; height: 900px; background: url(${art('night-ferry-wide')}) center / cover; filter: blur(90px) saturate(1.6); opacity: 0.6; -webkit-mask: radial-gradient(50% 50%, #000 25%, transparent); }
.room { position: absolute; inset: 0; perspective: 1500px; perspective-origin: 30% 45%; }
.screen { position: absolute; left: 604px; top: 40px; width: 690px; height: 388px; overflow: hidden; border-radius: 10px; background: url(${art('night-ferry-wide')}) center / cover; transform: rotateY(-13deg); box-shadow: 0 0 0 1px rgb(255 255 255 / 0.14), 0 0 120px rgb(96 160 170 / 0.32); }
.screen p { position: absolute; inset: auto 70px 26px 0; font-size: 25px; font-weight: 550; text-align: center; color: #e8e6df; text-shadow: 0 0 2px #000, 0 1px 4px #000, 0 0 12px rgb(0 0 0 / 0.6); }
.row { position: absolute; left: 604px; top: 454px; display: flex; gap: 16px; transform: rotateY(-13deg); transform-origin: 345px 0; }
.row i { flex: none; width: 128px; height: 192px; border-radius: 8px; background-size: cover; box-shadow: 0 0 0 1px rgb(255 255 255 / 0.12), 0 -14px 40px rgb(0 0 0 / 0.5); }
.shade { position: absolute; inset: 440px 0 0; background: linear-gradient(transparent 45%, rgb(0 0 0 / 0.72)); }
.words { position: absolute; inset: 52px auto 50px 60px; display: flex; flex-direction: column; width: 540px; }
.wordmark { display: flex; align-items: center; gap: 14px; font-size: 40px; font-weight: 800; font-stretch: 112%; letter-spacing: -0.045em; line-height: 1; }
.wordmark .mark { width: 42px; height: auto; flex: none; color: #f2a65a; }
h1 { margin: auto 0 26px; font-size: 80px; font-weight: 800; font-stretch: 112%; letter-spacing: -0.05em; line-height: 0.94; }
h1 span { display: block; white-space: nowrap; }
.words > p { color: #c9c2b8; font-size: 26px; font-weight: 500; letter-spacing: -0.01em; line-height: 1.3; }
</style>
<div class="spill"></div>
<div class="room"><div class="screen"><p>Count the passengers again.</p></div>
<div class="row">${POSTERS.map((name) => `<i style="background-image:url(${art(`${name}-poster`)})"></i>`).join('')}</div></div>
<div class="shade"></div>
<div class="words">
  <div class="wordmark"><svg class="mark" viewBox="0 0 32 26" fill="currentColor" aria-hidden="true"><path d="M1 11.7V5.6C1 2.7 3 1 6 1h25c-4.7 2.8-13.5 4.9-26.2 7-2.5.4-3.8 1.5-3.8 3.7ZM1 14.3v6.1c0 2.9 2 4.6 5 4.6h25c-4.7-2.8-13.5-4.9-26.2-7-2.5-.4-3.8-1.5-3.8-3.7Z"/></svg>Strimi</div>
  <h1><span>Your own</span> <span>streaming</span> <span>service.</span></h1>
  <p>Free and open source.</p>
</div>`

const browser = await chromium.launch()
const tab = await browser.newPage({ viewport: { width: 1200, height: 630 } })
await tab.setContent(page)
await tab.evaluate(() => document.fonts.ready)
await tab.screenshot({ path: join(root, 'public/og.png') })
await browser.close()
console.log('Drew public/og.png')
