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

export const MAGENTA = [255, 0, 255]
export const GREEN = [0, 255, 0]
export const TOAST = [0xf3, 0xf0, 0xea]
