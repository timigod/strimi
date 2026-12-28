/** Where the player may lead when another program on the same site opened it. */

/** The app and whatever holds it, or the player that was there before. */
export type WayOut = '/app' | '/watch'

/**
 * What must not be in one. Browsers read a backslash as a slash and drop line
 * breaks and tabs. `..`, also in code, climbs out of the place it starts in.
 */
const UNSAFE = /[\\\s]|:\/\/|\/(?:\.|%2e){2}(?:[/?#]|$)/i

/**
 * A path from the address bar, which anybody can write. It is used only when it
 * stays on this site and under `start`.
 */
export const safePath = (path: string | null, start: WayOut): string | undefined =>
  path?.startsWith(start) && !UNSAFE.test(path) ? path : undefined
