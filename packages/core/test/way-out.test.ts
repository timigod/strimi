import { describe, expect, it } from 'vitest'
import { safePath } from '../src/way-out.ts'

describe('a way out of the player', () => {
  it.each(['/app', '/app/', '/app/title/42', '/app/browse?genre=drama&page=2#top', '/app?tab=films', '/app/./home', '/app/wait..', '/app/..hidden', '/app/a;b=1', '/app/%20x', '/app/2f5c25'])('goes back to %s', (path) => {
    expect(safePath(path, '/app')).toBe(path)
  })
  it.each(['/watch', '/watch/', '/watch/42', '/watch?id=42&t=90'])('goes to the other player at %s', (path) => {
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
    ['a step up with a setting', '/app/..;/api/session'],
    ['the same in code', '/app/%2e%2E;a=b/api/session'],
    ['a longer word', '/application'],
    ['a longer word with a path', '/application/x'],
    ['a name before a site', '/app@evil.com'],
    ['a site that starts the same', '/app.evil.com'],
    ['a port', '/app:80'],
    ['a mark right after it', '/app#top'],
    ['a slash in code', '/app/..%2fapi'],
    ['the same in capitals', '/app/x%2Fy'],
    ['a backslash in code', '/app/x%5cy'],
    ['the same in capitals', '/app/x%5Cy'],
    ['a percent sign in code', '/app/%252e%252e/api'],
  ])('refuses %s', (_, path) => {
    expect(safePath(path, '/app')).toBeUndefined()
  })
  it('keeps the two ways apart', () => {
    expect(safePath('/watch/42', '/app')).toBeUndefined()
    expect(safePath('/app/title/42', '/watch')).toBeUndefined()
    for (const path of ['javascript:alert(1)', '//evil.com', 'https://evil.com', '/watch/../app', '/watching', '/watch@evil.com', '/watch/..;/app', '/watch/%2fapp']) {
      expect(safePath(path, '/watch')).toBeUndefined()
    }
  })
})
