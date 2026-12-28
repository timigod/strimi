import { PNG } from 'pngjs'

/** Counts pixels close to a colour in a screenshot. */
export function countPixels(screenshot, [r, g, b], tolerance = 40) {
  const { data } = PNG.sync.read(screenshot)
  let count = 0
  for (let at = 0; at < data.length; at += 4) {
    if (Math.abs(data[at] - r) <= tolerance && Math.abs(data[at + 1] - g) <= tolerance && Math.abs(data[at + 2] - b) <= tolerance) count += 1
  }
  return count
}

/** The sign in the styled subtitles, and the words that are part of the picture. */
export const SIGN = [0x7f, 0xe3, 0xff]
export const BURNED_IN = [0xff, 0xe0, 0x00]
export const TOAST = [0xf3, 0xf0, 0xea]
