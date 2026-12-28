/** Where the player may lead when another program on the same site opened it. */

/** The app and whatever holds it, or the player that was there before. */
export type WayOut = '/app' | '/watch'

/**
 * What must not be in one. Browsers read a backslash as a slash and drop line
 * breaks and tabs. `..`, also in code, climbs out of the place it starts in. So
 * does `..;` on servers that take what follows a semicolon for a setting. A slash,
 * a backslash or a percent sign in code can turn into any of these further on.
 */
const UNSAFE = /[\\\s]|:\/\/|%(?:2f|5c|25)|\/(?:\.|%2e){2}(?:[/?#;]|$)/i

/** `/application` only begins with the same letters as `/app`. */
const isUnder = (path: string, start: WayOut): boolean =>
  path === start || path.startsWith(`${start}/`) || path.startsWith(`${start}?`)

/**
 * A path from the address bar, which anybody can write. It is used only when it
 * stays on this site and under `start`.
 */
export const safePath = (path: string | null, start: WayOut): string | undefined =>
  path !== null && isUnder(path, start) && !UNSAFE.test(path) ? path : undefined
