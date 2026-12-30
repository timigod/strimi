import { describe, expect, it } from 'vitest'
import { agoWords, availability, boldParts, dayWords, monthWords, eventWords, lengthOf, roomLeft, timeLeft } from '../src/wording.ts'
import type { Phase } from '../src/wording.ts'

describe('how ready a title is', () => {
  it('says how many episodes there are to start with', () => {
    expect(availability({ inLibrary: true, readyEpisodes: 1, partial: true })).toBe('Ready · 1 ep')
    expect(availability({ inLibrary: true, readyEpisodes: 2, partial: true })).toBe('Ready · 2 eps')
    expect(availability({ inLibrary: true, readyEpisodes: 8 })).toBe('Ready')
    expect(availability({ inLibrary: true, readyEpisodes: 8, partial: false })).toBe('Ready')
    expect(availability({ inLibrary: true, readyEpisodes: null, requestStatus: 'downloading' })).toBe('Ready')
    expect(availability({ inLibrary: true, readyEpisodes: 0, partial: true })).toBe('Ready')
  })
  it.each<[Phase, string]>([
    ['upcoming', 'Not out yet'], ['searching', 'Getting it'], ['downloading', 'Getting it'], ['importing', 'Adding to the library'], ['stuck', 'Getting it'],
    ['queued', 'Waiting in queue'], ['waiting', 'Not found yet'], ['failed', 'Not found yet'], ['ready', 'Ready'],
  ])('%s is %s', (requestStatus, words) => {
    expect(availability({ inLibrary: false, requestStatus })).toBe(words)
  })
  it('says nothing about one nobody asked for', () => {
    expect(availability({ inLibrary: false })).toBeUndefined()
    expect(availability({ inLibrary: false, readyEpisodes: 3, requestStatus: null })).toBeUndefined()
  })
})

describe('lengths', () => {
  it.each([[112, '1 h 52 min'], [120, '2 h'], [45, '45 min'], [60, '1 h'], [0.2, '1 min'], [0, '1 min'], [-4, '1 min'], [59.6, '1 h'], [61, '1 h 1 min']])('%s minutes', (minutes, words) => {
    expect(lengthOf(minutes)).toBe(words)
  })
  it('counts what is left', () => {
    expect(timeLeft(30 * 60_000, 102 * 60_000)).toBe('1 h 12 min left')
  })
})

describe('bold words in a step', () => {
  it('are told apart', () => {
    expect(boldParts('Tap **Allow** twice')).toEqual([{ text: 'Tap ', bold: false }, { text: 'Allow', bold: true }, { text: ' twice', bold: false }])
    expect(boldParts('**Allow**')).toEqual([{ text: 'Allow', bold: true }])
    expect(boldParts('Plain')).toEqual([{ text: 'Plain', bold: false }])
    expect(boldParts('')).toEqual([])
  })
})

describe('days', () => {
  it.each([
    ['2026-12-29', 'Today'], ['2026-12-28T23:59:00Z', 'Yesterday'], ['2026-12-30', 'Tomorrow'], ['2026-12-27', '27 December'],
    ['2026-01-05', '5 January'], ['2025-12-31', '31 December 2025'], ['2027-02-10', '10 February 2027'],
  ])('%s is %s', (day, words) => {
    expect(dayWords(day, '2026-12-29')).toBe(words)
  })
  it.each([
    ['Yesterday', 'Yesterday'], ['Today', 'Today'], ['Dec 3, 2026', 'Dec 3, 2026'], [' 2 days ago\n', '2 days ago'], ['', ''],
    [' 2026-12-28 ', 'Yesterday'], ['2024-02-29', '29 February 2024'], ['2026-02-29', '2026-02-29'], ['2026-02-30', '2026-02-30'],
    ['2026-04-31', '2026-04-31'], ['2026-13-01', '2026-13-01'], ['2026-00-10', '2026-00-10'], ['2026-12-00', '2026-12-00'], ['2026-12-32', '2026-12-32'],
    ['2026-12-3', '2026-12-3'], ['2026-12-281', '2026-12-281'], ['On 2026-12-28', 'On 2026-12-28'], ['2026-12-28 or so', '2026-12-28 or so'],
  ])('%j from another site is said as %j', (text, words) => {
    expect(dayWords(text, '2026-12-29')).toBe(words)
  })
  it('labels diary months without inventing dates', () => {
    expect(monthWords('2026-12', '2026-01')).toBe('December')
    expect(monthWords('2025-01', '2026-12')).toBe('January 2025')
    expect(monthWords('2026/12', '2026-12')).toBe('2026/12')
    expect(monthWords('2026-13', '2026-12')).toBe('2026-13')
    expect(availability({ inLibrary: true, readyEpisodes: 62 })).toBe('Ready')
  })
  it('are named by month', () => {
    const months = Array.from({ length: 12 }, (_, index) => dayWords(`2024-${String(index + 1).padStart(2, '0')}-09`, '2026-12-29'))
    expect(months).toEqual(['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'].map((month) => `9 ${month} 2024`))
  })
  it('cross a year', () => {
    expect(dayWords('2026-12-31', '2027-01-01')).toBe('Yesterday')
    expect(dayWords('2026-12-30', '2027-01-01T08:00:00Z')).toBe('30 December 2026')
    expect(dayWords('2026-12-31', '2027-01-01T20:00:00Z')).toBe('Yesterday')
  })
})

describe('how long ago', () => {
  const HOUR = 3_600
  it.each([
    [-500, 'Just now'], [119, 'Just now'], [120, '2 min ago'], [HOUR - 1, '59 min ago'], [HOUR, '1 hour ago'], [2 * HOUR, '2 hours ago'],
    [24 * HOUR - 1, '23 hours ago'], [24 * HOUR, '1 day ago'], [9.5 * 24 * HOUR, '9 days ago'],
  ])('%s seconds', (seconds, words) => {
    expect(agoWords(1_000_000_000 - seconds, 1_000_000_000)).toBe(words)
  })
})

describe('the list of sign-ins', () => {
  it.each([
    ['sign_in', 'Signed in'], ['register', 'Joined from an invite'], ['passkey_added', 'Added a passkey'],
    ['device_removed', 'Signed out a device'], ['revoked', 'Lost access'], ['tv_connected', 'Connected a TV or app'],
    ['something_new', 'Used Strimi'],
  ])('%s is said as %s', (event, words) => {
    expect(eventWords(event)).toBe(words)
  })
})

describe('room for another request', () => {
  it('is mentioned only near the end', () => {
    expect(roomLeft(3, 5)).toBeUndefined()
    expect(roomLeft(4, 5)).toBe('You can ask for one more before you start watching something you asked for.')
    expect(roomLeft(5, 5)).toBe('You have 5 titles waiting that you have not started. Start or cancel one to ask for more.')
    expect(roomLeft(7, 5)).toContain('You have 5 titles')
    expect(roomLeft(90, null)).toBeUndefined()
  })
})
