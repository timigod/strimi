import { cssColour, cuesAt, fontFaces, fontNames, parseAss } from '@strimi/core'
import type { AssCue, AssLook, AssScript, AssSpan, Rect } from '@strimi/core'

/** Used for a font the video names and does not bring, and that is not on this device. */
const FALLBACK = 'Arial, "Liberation Sans", system-ui, sans-serif'
const RIGHT_TO_LEFT = /^[^\p{L}]*[\p{Script=Arabic}\p{Script=Hebrew}\p{Script=Syriac}\p{Script=Thaana}]/u
/** After a space, and between the letters of scripts that do not use any. */
const BREAKS = /(?<=\s)|(?<=[\u3040-\u30ff\u3400-\u9fff\uff00-\uffef])/

export interface StyledTrack {
  /** Shows what is on screen at `ms`. Costs next to nothing when that has not changed. */
  draw: (ms: number, picture: Rect) => void
  close: () => void
}

interface Run {
  look: AssLook
  text: string
  width: number
}

interface Row {
  runs: Run[]
  width: number
  height: number
  ascent: number
  rightToLeft: boolean
}

/** Draws a styled track on the player's canvas, with the browser's own text. */
export async function openStyled(canvas: HTMLCanvasElement, url: string, fontUrls: string[], redraw: () => void): Promise<StyledTrack> {
  const context = canvas.getContext('2d')
  if (!context) throw new Error('This browser cannot draw here')
  const ink = context
  const faces: FontFace[] = []
  let closed = false
  let drawn = ''
  const script: AssScript = parseAss(await (await fetchOk(url)).text())
  if (!script.cues.length) throw new Error('No readable subtitles')
  /** Height over and under the baseline, for a font one pixel in size. */
  let shapes = new Map<string, { ascent: number; descent: number }>()

  // Paint immediately, then measure again when the attached fonts arrive.
  void Promise.all(fontUrls.map(async (address) => {
    try {
      const attachment = await (await fetchOk(address)).arrayBuffer()
      for (const file of fontFaces(attachment)) {
        const names = fontNames(file)
        if (!names) continue
        for (const name of names.families) {
          if (closed) return
          const face = new FontFace(name, file, {
            weight: String(names.weight ?? (names.bold ? 700 : 400)),
            style: names.slant ?? (names.italic ? 'italic' : 'normal'),
          })
          if (!await face.load().catch(() => undefined)) continue
          if (closed) return
          document.fonts.add(face)
          faces.push(face)
        }
      }
    } catch { /* One broken font is no reason to show no words. */ }
  })).then(() => {
    shapes = new Map()
    drawn = ''
    if (!closed) redraw()
  })

  function draw(ms: number, picture: Rect): void {
    const width = Math.round(picture.width * devicePixelRatio)
    const height = Math.round(picture.height * devicePixelRatio)
    if (width === 0 || height === 0) return
    const cues = cuesAt(script.cues, ms)
    const next = `${picture.x} ${picture.y} ${width} ${height} ${cues.map((cue) => script.cues.indexOf(cue)).join()}`
    if (next === drawn) return
    drawn = next
    Object.assign(canvas.style, {
      left: `${picture.x}px`, top: `${picture.y}px`, width: `${picture.width}px`, height: `${picture.height}px`,
    })
    // Setting a size also clears the canvas.
    canvas.width = width
    canvas.height = height
    const across = width / script.width
    const scale = height / script.height
    // Centre the whole stack, including cues that wrap onto several rows.
    const measured = cues.map((cue) => {
      const rows = rowsOf(cue, scale, width - (cue.marginL + cue.marginR) * across)
      const tall = rows.reduce((sum, row) => sum + row.height, 0)
      const column = (cue.alignment - 1) % 3
      const band = Math.floor((cue.alignment - 1) / 3)
      return { cue, rows, tall, column, band }
    })
    const middle = measured.reduce((sum, line) => sum + (!line.cue.at && line.band === 1 ? line.tall : 0), 0)
    const taken = [0, (height - middle) / 2, 0]
    for (const { cue, rows, tall, column, band } of measured) {
      const [least, most] = [cue.marginL * across, width - cue.marginR * across]
      const x = cue.at ? cue.at.x * across : least + ((most - least) * column) / 2
      let top: number
      if (cue.at) top = cue.at.y * scale - (tall * (2 - band)) / 2
      else {
        const edge = cue.marginV * scale + (taken[band] as number)
        top = band === 0 ? height - edge - tall : band === 1 ? taken[1]! : edge
        taken[band] = (taken[band] as number) + tall
      }
      paint(cue, rows, x, top, column, scale)
    }
  }

  /** Breaks a cue into the rows that fit, and measures them. */
  function rowsOf(cue: AssCue, scale: number, room: number): Row[] {
    return cue.lines.flatMap((line) => {
      const rows: Run[][] = [[]]
      let used = 0
      for (const span of line) {
        ink.font = fontOf(span, scale)
        for (const text of span.text.split(BREAKS)) {
          const { width } = ink.measureText(text)
          let row = rows.at(-1) as Run[]
          if (script.wraps && used > 0 && used + ink.measureText(text.trimEnd()).width > room) {
            rows.push((row = []))
            used = 0
          }
          const before = row.at(-1)
          if (before?.look === span) before.text += text
          else row.push({ look: span, text, width: 0 })
          used += width
        }
      }
      return rows.map((runs) => measured(runs, line[0] ?? (cue.lines.flat()[0] as AssSpan), scale))
    })
  }

  function measured(runs: Run[], first: AssLook, scale: number): Row {
    const end = runs.at(-1)
    if (end) end.text = end.text.trimEnd()
    let ascent = 0
    for (const run of runs) {
      ink.font = fontOf(run.look, scale)
      run.width = ink.measureText(run.text).width
      ascent = Math.max(ascent, emOf(run.look, scale) * shapeOf(run.look).ascent)
    }
    return {
      runs,
      width: runs.reduce((sum, run) => sum + run.width, 0),
      height: Math.max(...(runs.length ? runs.map((run) => run.look.size) : [first.size / 2])) * scale,
      ascent,
      rightToLeft: RIGHT_TO_LEFT.test(runs.map((run) => run.text).join('')),
    }
  }

  function paint(cue: AssCue, rows: Row[], x: number, top: number, column: number, scale: number): void {
    const placed: { run: Run; x: number; y: number; rightToLeft: boolean }[] = []
    for (const row of rows) {
      let left = x - (row.width * column) / 2
      if (cue.boxed && row.runs[0]) {
        const { outline, outlineColour } = row.runs[0].look
        const edge = outline * scale
        ink.fillStyle = cssColour(outlineColour)
        ink.fillRect(left - edge, top - edge, row.width + 2 * edge, row.height + 2 * edge)
      }
      for (const run of row.rightToLeft ? row.runs.toReversed() : row.runs) {
        placed.push({ run, x: left, y: top + row.ascent, rightToLeft: row.rightToLeft })
        left += run.width
      }
      top += row.height
    }
    // Every shadow, then every outline, then the words, so no letter covers its neighbour.
    for (const layer of ['shadow', 'outline', 'words'] as const) {
      for (const { run, x: left, y, rightToLeft } of placed) {
        const { look, text } = run
        const edge = cue.boxed ? 0 : look.outline * scale
        const offset = look.shadow * scale
        ink.font = fontOf(look, scale)
        ink.direction = rightToLeft ? 'rtl' : 'ltr'
        ink.textAlign = 'left'
        ink.lineJoin = 'round'
        ink.lineWidth = edge * 2
        if (layer === 'shadow' && offset > 0 && !cue.boxed) {
          ink.fillStyle = ink.strokeStyle = cssColour(look.shadowColour)
          if (edge > 0) ink.strokeText(text, left + offset, y + offset)
          else ink.fillText(text, left + offset, y + offset)
        } else if (layer === 'outline' && edge > 0) {
          ink.strokeStyle = cssColour(look.outlineColour)
          ink.strokeText(text, left, y)
        } else if (layer === 'words') {
          ink.fillStyle = cssColour(look.fill)
          ink.fillText(text, left, y)
        }
      }
    }
  }

  const slant = ({ bold, italic }: AssLook): string => `${italic ? 'italic ' : ''}${bold ? 700 : 400}`
  const familyOf = (look: AssLook): string => `${quoted(look.font)}, ${FALLBACK}`

  function shapeOf(look: AssLook): { ascent: number; descent: number } {
    const font = `${slant(look)} 100px ${familyOf(look)}`
    let shape = shapes.get(font)
    if (!shape) {
      ink.font = font
      const { fontBoundingBoxAscent, fontBoundingBoxDescent } = ink.measureText('x')
      shape = { ascent: fontBoundingBoxAscent / 100, descent: fontBoundingBoxDescent / 100 }
      shapes.set(font, shape)
    }
    return shape
  }
  /** A size in a script is the height of the line. In CSS it is that of the letters' square. */
  function emOf(look: AssLook, scale: number): number {
    const { ascent, descent } = shapeOf(look)
    return (look.size * scale) / (ascent + descent)
  }
  const fontOf = (look: AssLook, scale: number): string => `${slant(look)} ${emOf(look, scale)}px ${familyOf(look)}`

  return {
    draw,
    close: () => {
      closed = true
      for (const face of faces) document.fonts.delete(face)
      canvas.width = 0
    },
  }
}

const quoted = (name: string): string => `"${name.replace(/["\\\n]/g, '')}"`

async function fetchOk(url: string): Promise<Response> {
  const response = await fetch(url)
  if (!response.ok) throw new Error(`${response.status} for a subtitle file`)
  return response
}
