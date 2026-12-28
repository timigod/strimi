import { describe, expect, it } from 'vitest'
import { safePath } from '../src/way-out.ts'

describe('a way out of the player', () => {
  it.each(['/app', '/app/', '/app/title/42', '/app/browse?genre=drama&page=2#top', '/app?tab=films', '/app/./home', '/app/wait..', '/app/..hidden'])('goes back to %s', (path) => {
    expect(safePath(path, '/app')).toBe(path)
  })
  it.each(['/watch', '/watch/42', '/watch?id=42&t=90'])('goes to the other player at %s', (path) => {
    expect(safePath(path, '/watch')).toBe(path)
  })
  it.each([
    ['nothing', null],
    ['an empty one', ''],
    ['a script', 'javascript:alert(1)'],
    ['a script that names the app', 'javascript:alert(1)///app'],
    ['data', 'data:text/html,/app'],
    ['another site', 'https://evil.com'],
    ['another site with the same path', 'https://evil.com/app'],
    ['another site without a protocol', '//evil.com'],
    ['the same with the path', '//evil.com/app'],
    ['one with a backslash', '/\\evil.com/app'],
    ['a backslash further on', '/app\\..\\..\\evil.com'],
    ['a protocol further on', '/app/https://evil.com'],
    ['a hidden tab', '/\t/evil.com/app'],
    ['a tab further on', '/app/.\t./logout'],
    ['a line break', '/app\n/x'],
    ['a space before it', ' /app'],
    ['a path without its slash', 'app/title'],
    ['somewhere else on this site', '/api/session'],
    ['the app further on', '/x/app'],
    ['steps up and out', '/app/../api/session'],
    ['steps up in code', '/app/%2e%2E/api/session'],
    ['steps up in half code', '/app/.%2e/api/session'],
    ['a step up at the end', '/app/..'],
    ['a step up before a question', '/app/..?a=b'],
    ['a step up before a mark', '/app/..#top'],
    ['steps up to another site', '/app/..//evil.com'],
  ])('refuses %s', (_, path) => {
    expect(safePath(path, '/app')).toBeUndefined()
  })
  it('keeps the two ways apart', () => {
    expect(safePath('/watch/42', '/app')).toBeUndefined()
    expect(safePath('/app/title/42', '/watch')).toBeUndefined()
    for (const path of ['javascript:alert(1)', '//evil.com', 'https://evil.com', '/watch/../app']) {
      expect(safePath(path, '/watch')).toBeUndefined()
    }
  })
})
