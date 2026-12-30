import { useEffect, useRef, useState } from 'preact/hooks'
import { WIDE } from './titles.ts'
import { Choice, Icon, Picture, useSeen, wantsStill } from './parts.tsx'

type Sound = 'japanese' | 'english'
type Look = 'styled' | 'plain'
type Size = 'S' | 'M' | 'L' | 'XL'
const SOUNDS = [['japanese', 'Japanese'], ['english', 'English']] as const
const LOOKS = [['styled', 'Styled'], ['plain', 'Plain']] as const
const SIZES = [['S', 'S'], ['M', 'M'], ['L', 'L'], ['XL', 'XL']] as const
/** The app's own sizes: shares of the picture's height, and the least a phone gets. */
const SHARE: Record<Size, number> = { S: 0.042, M: 0.054, L: 0.068, XL: 0.086 }
const LEAST: Record<Size, number> = { S: 13, M: 16, L: 20, XL: 25 }

const SIGN = ['Night ferry', 'Boarding here']
const LINES = ['The last boat left an hour ago.', 'Then what is that?', 'Count the passengers again.', 'I did. Twice.']

/** Draws the words where the file puts them, in the font it brings, the way the player does. */
function drawStyled(canvas: HTMLCanvasElement, line: string | undefined): void {
  const { clientWidth, clientHeight } = canvas
  const pen = canvas.getContext('2d')
  if (!pen || !clientWidth) return
  const sharp = Math.min(3, devicePixelRatio || 1)
  canvas.width = Math.round(clientWidth * sharp)
  canvas.height = Math.round(clientHeight * sharp)
  const high = canvas.height
  const write = (text: string, font: string, x: number, y: number, color: string, edge: string, wide: number): void => {
    pen.font = font
    pen.lineWidth = wide
    pen.strokeStyle = edge
    pen.strokeText(text, x, y)
    pen.fillStyle = color
    pen.fillText(text, x, y)
  }
  pen.textAlign = 'center'
  pen.textBaseline = 'middle'
  pen.lineJoin = 'round'
  // The sign's own words go right under the sign, in its own light.
  const x = canvas.width / 2 - 0.42 * high
  // On a phone they stop shrinking while they can still be read.
  const [big, small] = [Math.max(14 * sharp, high * 0.066), Math.max(12 * sharp, high * 0.038)]
  write(SIGN[0] ?? '', `900 ${big}px "Archivo Sign", Archivo, sans-serif`, x, high * 0.455 + big / 2, '#ffd9a0', '#1a1410', big * 0.21)
  write(SIGN[1] ?? '', `700 ${small}px "Archivo Sign", Archivo, sans-serif`, x, high * 0.463 + big + small / 2, '#ffd9a0', '#1a1410', small * 0.29)
  if (line) write(line, `italic 650 ${Math.max(15 * sharp, high * 0.048)}px Archivo, sans-serif`, canvas.width / 2, high * 0.905, '#fff6e4', '#5a2413', Math.max(3 * sharp, high * 0.0125))
}

export function Watch() {
  const [ref, seen] = useSeen<HTMLDivElement>()
  const canvas = useRef<HTMLCanvasElement>(null)
  const [sound, setSound] = useState<Sound>('japanese')
  const [look, setLook] = useState<Look>('styled')
  const [size, setSize] = useState<Size>('M')
  const [at, setAt] = useState(0)
  const [playing, setPlaying] = useState(false)
  const pressed = useRef(false)
  const line = sound === 'japanese' ? LINES[at % LINES.length] : undefined

  useEffect(() => {
    if (seen && !pressed.current && !wantsStill()) setPlaying(true)
  }, [seen])
  useEffect(() => {
    if (!playing || !seen) return
    const next = setInterval(() => setAt((now) => now + 1), 3200)
    return () => clearInterval(next)
  }, [playing, seen])
  useEffect(() => {
    const element = canvas.current
    if (!element || look !== 'styled') return
    const draw = (): void => drawStyled(element, line)
    const watcher = new ResizeObserver(draw)
    watcher.observe(element)
    void Promise.all([document.fonts.load('900 20px "Archivo Sign"'), document.fonts.load('650 20px Archivo')]).then(draw)
    return () => watcher.disconnect()
  }, [look, line])

  const pause = (): void => {
    pressed.current = true
    setPlaying(!playing)
  }
  const plain = look === 'plain' ? [SIGN.join('. ') + '.', line].filter(Boolean) : []
  return (
    <figure class="watch dark-room" data-scene="watch" data-playing={playing || undefined}>
      <div class="picture" ref={ref}>
        <span class="frame" data-on><Picture src={WIDE.pier} /></span>
        {look === 'styled'
          ? <canvas ref={canvas} role="img" aria-label={[...SIGN, line].filter(Boolean).join('. ')} />
          : <div class="stage" style={{ '--share': SHARE[size], '--least': `${LEAST[size]}px` }}>{plain.map((words) => <p key={words}>{words}</p>)}</div>}
        <button class="round" type="button" aria-label={playing ? 'Pause' : 'Play'} onClick={pause}><Icon name={playing ? 'pause' : 'play'} /></button>
      </div>
      <div class="panel" role="group" aria-label="Audio and subtitles">
        <div><h3>Audio</h3><Choice label="Audio" options={SOUNDS} value={sound} onChange={setSound} /></div>
        <div><h3>Subtitles</h3><Choice label="Subtitles" options={LOOKS} value={look} onChange={setLook} /></div>
        <div>
          <h3>Size {look === 'styled' && <small>From subtitle file</small>}</h3>
          <Choice label="Size" options={SIZES} value={size} onChange={setSize} disabled={look === 'styled'} />
        </div>
        <p role="status">{sound === 'japanese' ? 'Japanese audio. English subtitles are enabled automatically.' : 'English audio. Only the sign is translated.'}</p>
      </div>
    </figure>
  )
}
