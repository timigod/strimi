import { describe, expect, it } from 'vitest'
import { pathTo, routeAt, safeNext, tabOf, watchedAt } from '../src/routes.ts'
import type { Route } from '../src/routes.ts'

const LONG = 'a'.repeat(64)
const TOKEN = 'b'.repeat(128)

describe('addresses', () => {
  it.each<[string, Route]>([
    ['/app', { page: 'home' }],
    ['/app/browse', { page: 'browse' }],
    ['/app/library', { page: 'library' }],
    ['/app/connect', { page: 'connect' }],
    ['/app/you', { page: 'you' }],
    ['/app/manage', { page: 'manage' }],
    ['/app/add-device', { page: 'add-device' }],
    ['/app/title/movie/1', { page: 'title', kind: 'movie', id: '1' }],
    ['/app/title/tv/999999999', { page: 'title', kind: 'tv', id: '999999999' }],
    [`/app/title/item/${LONG}`, { page: 'title', kind: 'item', id: LONG }],
    [`/app/invite/${TOKEN}`, { page: 'invite', token: TOKEN }],
  ])('%s is a page and back', (path, route) => {
    expect(routeAt(path)).toEqual(route)
    expect(routeAt(`${path}/`)).toEqual(route)
    expect(pathTo(route)).toBe(path)
  })

  it.each([
    '', '/', '/apps', '/app/nothing', '/app/browse/x', '/x/app/browse', '/app/title', '/app/title/movie', '/app/title/movie/0', '/app/title/movie/01',
    '/app/title/movie/1234567890', '/app/title/movie/1x', '/app/title/book/1', '/x/app/title/movie/1', '/app/title/movie/1/more',
    `/app/title/item/${LONG}a`, '/app/title/item/a.b', '/app/title/item/', '/app/invite/', `/app/invite/${TOKEN}b`, '/app/invite/a.b', '/x/app/invite/a', '/app/invite/a/b', '/app/watch/1',
  ])('%s is no page', (path) => {
    expect(routeAt(path)).toBeUndefined()
  })

  it('knows what is being watched', () => {
    expect(watchedAt('/app/watch/ab-1_2')).toBe('ab-1_2')
    expect(watchedAt(`/app/watch/${LONG}/`)).toBe(LONG)
    for (const path of ['/app', '/app/watch/', `/app/watch/${LONG}a`, '/app/watch/a/b', '/x/app/watch/a', '/app/watch/a.b']) expect(watchedAt(path)).toBeUndefined()
  })
})

describe('the tab somebody is on', () => {
  it('stays when a title is opened', () => {
    expect(tabOf({ page: 'title', kind: 'tv', id: '1' }, 'browse')).toBe('browse')
  })
  it('is the one the page is under', () => {
    expect(tabOf({ page: 'library' }, 'home')).toBe('library')
    expect(tabOf({ page: 'manage' }, 'home')).toBe('you')
    expect(tabOf({ page: 'add-device' }, 'you')).toBe('home')
    expect(tabOf({ page: 'invite', token: 'a' }, 'you')).toBe('home')
  })
})

describe('where to go after signing in', () => {
  it.each(['/app', '/app/title/movie/123', '/app/you', `/app/${TOKEN}`])('%s', (path) => {
    expect(safeNext(path)).toBe(path)
  })
  it.each([null, '', '/', '/app/', '/application', '//app', '/app//x', '/app/..', '/app/a?b', '/app/a#b', '/app/%2e', '/app/a/', 'https://x/app', ' /app', '/app\n', '/x/app', `/app/${TOKEN}b`])('not %s', (path) => {
    expect(safeNext(path)).toBeUndefined()
  })
  it('is not longer than the server takes', () => {
    const longest = `/app${`/${'a'.repeat(126)}`.repeat(4)}`
    expect(longest).toHaveLength(512)
    expect(safeNext(longest)).toBe(longest)
    expect(safeNext(`${longest}a`)).toBeUndefined()
  })
})
