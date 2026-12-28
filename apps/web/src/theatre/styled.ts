import JASSUB from 'jassub'

const WASM = '/wasm/jassub-worker.wasm'
const WORKER = '/wasm/jassub-worker.js'
const FALLBACK_FONT = 'liberation sans'

let renderer: JASSUB | undefined

/**
 * Draws a styled track on the permanent canvas. A canvas can be handed to a
 * worker only once, so the renderer is made once and given new tracks.
 */
export async function drawStyled(
  video: HTMLVideoElement,
  canvas: HTMLCanvasElement,
  url: string,
  fonts: string[],
): Promise<void> {
  if (renderer) {
    await renderer.ready
    await renderer.renderer.addFonts(fonts)
    await renderer.renderer.setTrackByUrl(url)
  } else {
    renderer = new JASSUB({
      video,
      canvas,
      subUrl: url,
      fonts,
      // One renderer for every browser, at the address people can replace.
      wasmUrl: WASM,
      modernWasmUrl: WASM,
      wasmWorkerUrl: WORKER,
      modernWasmWorkerUrl: WORKER,
      availableFonts: { [FALLBACK_FONT]: '/wasm/liberation-sans.woff2' },
      defaultFont: FALLBACK_FONT,
      // Never looks for a font on the device or the internet.
      queryFonts: false,
    })
    await renderer.ready
  }
  await renderer.resize(true)
}
