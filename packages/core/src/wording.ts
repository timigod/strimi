/** The few words said about a title: how long, how ready, how recent. */

export type Phase = 'upcoming' | 'queued' | 'searching' | 'downloading' | 'importing' | 'ready' | 'waiting' | 'stuck' | 'failed'

export interface Standing {
  mediaType?: 'movie' | 'tv' | null
  /** Whether at least one part of it can be watched. */
  inLibrary: boolean
  readyEpisodes?: number | null
  /** False once every episode there is has come. */
  partial?: boolean
  requestStatus?: Phase | null
}

const COMING: Record<Phase, string | undefined> = {
  upcoming: 'Not out yet',
  queued: 'Waiting in queue',
  searching: 'Getting it',
  downloading: 'Getting it',
  importing: 'Adding to the library',
  stuck: 'Getting it',
  waiting: 'Not found yet',
  failed: 'Not found yet',
  ready: 'Ready',
}

const counted = (count: number, one: string): string => `${count} ${one}${count === 1 ? '' : 's'}`

/** Only count episodes when the show is known to be incomplete. */
export function availability(title: Standing): string | undefined {
  if (!title.inLibrary) return title.requestStatus ? COMING[title.requestStatus] : undefined
  if (title.readyEpisodes && title.partial === true) return `Ready · ${counted(title.readyEpisodes, 'ep')}`
  return 'Ready'
}

/** `1 h 52 min`, as on the back of a box. */
export function lengthOf(minutes: number): string {
  const whole = Math.max(1, Math.round(minutes))
  const [hours, rest] = [Math.floor(whole / 60), whole % 60]
  return [hours > 0 && `${hours} h`, rest > 0 && `${rest} min`].filter(Boolean).join(' ')
}

export const timeLeft = (positionMs: number, durationMs: number): string => `${lengthOf((durationMs - positionMs) / 60_000)} left`

/** Splits `Tap **Allow** twice` into its plain and its bold parts. */
export const boldParts = (text: string): { text: string; bold: boolean }[] =>
  text.split('**').map((part, index) => ({ text: part, bold: index % 2 === 1 })).filter((part) => part.text !== '')

const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December']
export function monthWords(month: string, todayMonth: string): string {
  if (!isDay(`${month}-01`)) return month
  const [year, number] = month.split('-') as [string, string]
  const name = MONTHS[Number(number) - 1] as string
  return year === todayMonth.slice(0, 4) ? name : `${name} ${year}`
}

const DAY_MS = 86_400_000
const dayNumber = (day: string): number => Math.round(Date.parse(day.slice(0, 10)) / DAY_MS)
/** A day that is not in the calendar turns into another one, or into none. */
const isDay = (day: string): boolean => new Date(`${day}T00:00:00Z`).toJSON()?.slice(0, 10) === day

/**
 * A day as somebody would say it. `today` is a day too, such as `2026-12-29`.
 * Other sites write theirs in words already, and those stay as they are.
 */
export function dayWords(text: string, today: string): string {
  const said = text.trim()
  const day = /^(\d{4}-\d{2}-\d{2})(?:T|$)/.exec(said)?.[1]
  if (!day || !isDay(day)) return said
  const ago = dayNumber(today) - dayNumber(day)
  if (ago === 0) return 'Today'
  if (ago === 1) return 'Yesterday'
  if (ago === -1) return 'Tomorrow'
  const [year, month, date] = day.split('-').map(Number) as [number, number, number]
  const words = `${date} ${MONTHS[month - 1]}`
  return year === Number(today.slice(0, 4)) ? words : `${words} ${year}`
}

/** How long ago something was, in seconds since 1970 for both. */
export function agoWords(then: number, now: number): string {
  const minutes = Math.floor((now - then) / 60)
  if (minutes < 2) return 'Just now'
  if (minutes < 60) return `${minutes} min ago`
  if (minutes < 24 * 60) return `${counted(Math.floor(minutes / 60), 'hour')} ago`
  return `${counted(Math.floor(minutes / 24 / 60), 'day')} ago`
}

const EVENTS: Record<string, string> = {
  sign_in: 'Signed in',
  register: 'Joined from an invite',
  passkey_added: 'Added a passkey',
  device_removed: 'Signed out a device',
  revoked: 'Lost access',
  tv_connected: 'Connected a TV or app',
}

/** What somebody did, in the list of sign-ins. The server's own name for it is never shown. */
export const eventWords = (event: string): string => EVENTS[event] ?? 'Used Strimi'

/** Said only when somebody has nearly used up what they may ask for. */
export function roomLeft(count: number, limit: number | null): string | undefined {
  if (limit === null || count < limit - 1) return undefined
  if (count === limit - 1) return 'You can ask for one more before you start watching something you asked for.'
  return `You have ${limit} titles waiting that you have not started. Start or cancel one to ask for more.`
}
