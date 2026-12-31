/**
 * Every other program Strimi can ask, in one: the catalog that takes requests,
 * the two that fetch, the critics, somebody's other diary, and the pictures.
 * It knows the same made-up titles as the media server.
 */
import fs from 'node:fs/promises'
import http from 'node:http'
import path from 'node:path'
import { criticsOf, ensureArt, FILMS, GENRES, SHOWS, TITLES, told, WRITTEN } from './world.mjs'

export const SERVICE_KEY = 'bench-service-key-93d0'
const BRIDGE_SECRET = 'bench-bridge-secret-5f12'
const MINUTE = 60_000
const iso = (minutesAgo) => new Date(Date.now() - minutesAgo * MINUTE).toISOString()
/** The film the other diary does not let go of at the first try. */
export const HELD_ON_TO = 'Salt and Signal'
/** The films the other diary does not take at the first try, because it signed them out. */
export const REFUSED = ['Paper Satellites', 'The Long Orchard', 'Nine Quiet Rooms']
const OLD = { missing: 3 * 24 * 60, downloading: 95, searching: 0 }

export async function startOtherServices({ ratingBatch, discover } = {}) {
  const art = await ensureArt()
  const requests = []
  const ratings = { available: true }
  /** What has been asked for, oldest first. */
  let orders = TITLES.filter((title) => title.by).map((title, index) => ({
    id: index + 10, title, by: `jf-${title.by}`, at: iso(OLD[title.order] ?? (title.here + 0.4) * 24 * 60),
  }))
  /** Everybody's other diary, and the copies in all of them. */
  const diaries = new Map()
  const copies = new Map()
  const refused = new Set()

  const orderOf = (title) => orders.find((order) => order.title === title)
  /** 5 is here, 4 is partly here, 3 is on its way. */
  const statusOf = (title) => {
    if (title.here === undefined) return orderOf(title) ? 3 : 1
    return title.seasons?.some((season) => season.here < season.episodes.length) ? 4 : 5
  }
  const list = (titles) => ({ page: 1, totalPages: 1, totalResults: titles.length, results: titles.map((title) => told(title)) })
  const page = (title) => ({ ...told(title, true), mediaInfo: { id: title.id, status: statusOf(title) } })
  const isOut = (title) => title.released <= new Date().toISOString().slice(0, 10)

  // Let the client's idle pool retire sockets first. Otherwise a new request
  // can land just as the fixture closes a connection between browser walks.
  const server = http.createServer({ keepAliveTimeout: 120_000 }, async (request, response) => {
    const url = new URL(request.url, 'http://others')
    requests.push({ method: request.method, path: url.pathname, headerNames: Object.keys(request.headers) })
    const send = (status, body, type = 'application/json') => {
      response.writeHead(status, { 'Content-Type': type })
      response.end(body)
    }
    const json = (value, status = 200) => send(status, JSON.stringify(value))
    const [program, ...rest] = url.pathname.split('/').filter(Boolean)
    const route = rest.join('/')
    const query = url.searchParams
    const body = async () => JSON.parse(Buffer.concat(await request.toArray()).toString() || '{}')
    const find = (id) => TITLES.find((title) => title.id === Number(id))
    try {
      if (program === 'pictures') return send(200, await fs.readFile(path.join(art, path.basename(url.pathname))), 'image/jpeg')
      const keyed = program === 'tmdb' ? query.get('api_key') : request.headers['x-api-key'] ?? request.headers['x-strimi-bridge-secret']
      if (keyed !== (program === 'bridge' ? BRIDGE_SECRET : SERVICE_KEY)) return json({}, 401)

      if (program === 'tmdb') return json({ results: route.endsWith('/reviews') && find(rest[1])?.scores ? WRITTEN : [] })
      if (program === 'catalog') {
        const [, , what, more] = rest
        if (what === 'genres') return json(GENRES)
        if (what === 'discover') {
          const titles = { trending: TITLES.toReversed(), movies: FILMS.toReversed(), tv: SHOWS }[more]
          const genre = Number(query.get('genre'))
          const result = list(titles.filter((title) => !genre || title.genres.some((one) => one.id === genre)))
          if (discover) return discover(result, Number(query.get('page') ?? 1), json)
          return json(result)
        }
        if (what === 'search') return json(list(TITLES.filter((title) => title.name.toLowerCase().includes(query.get('query').toLowerCase()))))
        if ((what === 'movie' || what === 'tv') && find(more)?.kind === what) return json(page(find(more)))
        if (what === 'media' && request.method === 'DELETE') {
          orders = orders.filter((order) => order.title.id !== Number(more))
          return send(204)
        }
        if (what === 'request' && request.method === 'POST') {
          const title = find((await body()).mediaId)
          orders.push({ id: orders.length + 100, title, by: 'jf-key', at: iso(0) })
          return json({}, 201)
        }
        if (what === 'request') {
          const results = orders.map(({ id, title, by, at }) => ({
            id, status: 2, type: title.kind, is4k: false, createdAt: at, media: { tmdbId: title.id, status: statusOf(title) },
            requestedBy: { id: by === 'jf-key' ? 1 : 2, jellyfinUserId: by }, seasons: title.seasons?.slice(0, 1).map((season) => ({ seasonNumber: season.number })) ?? [],
          }))
          return json({ results: query.get('skip') === '0' ? results : [], pageInfo: { results: results.length } })
        }
      }
      const wanted = orders.map((order) => order.title)
      if (program === 'films' && route === 'api/v3/movie') {
        return json(wanted.filter((title) => title.kind === 'movie').map((title) => ({ id: title.id, tmdbId: title.id, title: title.name, hasFile: title.here !== undefined, isAvailable: isOut(title) })))
      }
      if (program === 'shows' && route === 'api/v3/series') {
        const shows = SHOWS.filter((title) => title.here !== undefined || orderOf(title))
        return json(shows.map((title) => ({ id: title.id, tmdbId: title.id, title: title.name, seasons: title.seasons.map((season) => ({
          seasonNumber: season.number, monitored: season.number === 1,
          statistics: { episodeFileCount: title.here === undefined ? 0 : season.here, episodeCount: season.released ? 0 : season.episodes.length, totalEpisodeCount: season.episodes.length },
        })) })))
      }
      if (route === 'api/v3/queue') {
        const coming = wanted.filter((title) => title.order === 'downloading' && title.kind === (program === 'films' ? 'movie' : 'tv'))
        return json({ records: coming.map((title) => ({
          id: title.id, movieId: title.id, seriesId: title.id, seasonNumber: 1, episodeId: title.id * 10 + 3, size: 4_000, sizeleft: 1_480,
          status: 'downloading', trackedDownloadState: 'downloading', trackedDownloadStatus: 'ok', timeleft: '00:14:00',
        })) })
      }
      if (route === 'api/v3/command') return json({}, 201)
      if (request.method === 'DELETE') return json({})

      if (route === 'internal/ratings/batch') {
        if (!ratings.available) return json({}, 503)
        const { items } = await body()
        if (ratingBatch) return ratingBatch(items, json)
        const found = items.map(({ mediaType, id }) => {
          const scores = find(id)?.scores
          return [`${mediaType}:${id}`, { metacritic: scores?.[0] ?? null, rottenTomatoes: scores?.[1] ?? null }]
        })
        return json({ complete: true, ratings: Object.fromEntries(found) })
      }
      if (rest[1] === 'reviews') {
        const title = find(rest[3])
        return json(isOut(title) ? criticsOf(title, Number(query.get('season')) || undefined) : { unreleased: true })
      }
      if (rest[1] === 'letterboxd') {
        const said = request.method === 'GET' ? { userId: query.get('userId') } : await body()
        const known = diaries.get(said.userId) ?? { connected: false, status: 'disconnected' }
        const now = {
          connect: { connected: true, status: 'connected', username: said.username, displayName: said.username, autoLog: true },
          settings: { ...known, autoLog: said.autoLog },
          disconnect: { connected: false, status: 'disconnected' },
        }[rest[2]] ?? known
        diaries.set(said.userId, now)
        if (rest[2] === 'sync') {
          const once = `${said.userId} ${said.entry.tmdbId}`
          if (REFUSED.includes(find(said.entry.tmdbId)?.name) && !refused.has(once)) {
            refused.add(once)
            return json({ ok: false, retryable: false, authLost: true, message: 'Reconnect Letterboxd to keep syncing.' }, 409)
          }
          const remoteEntryId = said.entry.remoteEntryId ?? `copy-${copies.size + 1}`
          copies.set(remoteEntryId, { held: find(said.entry.tmdbId)?.name === HELD_ON_TO })
          return json({ ok: true, remoteEntryId })
        }
        if (rest[2] === 'undo') {
          const copy = copies.get(said.remoteEntryId)
          if (copy?.held) {
            copy.held = false
            return json({ ok: false, retryable: false, message: 'Letterboxd did not accept this diary entry.' }, 422)
          }
          return json({ ok: true })
        }
        return json(rest[2] === 'status' ? now : { ok: true, ...now })
      }
      return json({}, 404)
    } catch (error) {
      send(500, String(error), 'text/plain')
    }
  })
  await new Promise((done) => server.listen(0, '127.0.0.1', done))
  const origin = `http://127.0.0.1:${server.address().port}`
  return {
    origin,
    requests,
    ratings,
    /** The settings that make Strimi use all of it. */
    env: {
      STRIMI_REQUESTS_URL: `${origin}/catalog`, STRIMI_REQUESTS_API_KEY: SERVICE_KEY,
      STRIMI_RADARR_URL: `${origin}/films`, STRIMI_RADARR_API_KEY: SERVICE_KEY,
      STRIMI_SONARR_URL: `${origin}/shows`, STRIMI_SONARR_API_KEY: SERVICE_KEY,
      STRIMI_RATINGS_BRIDGE_URL: `${origin}/bridge`, STRIMI_REVIEWS_BRIDGE_URL: `${origin}/bridge`, STRIMI_DIARY_SYNC_BRIDGE_URL: `${origin}/bridge`,
      STRIMI_BRIDGE_SECRET: BRIDGE_SECRET,
      STRIMI_TMDB_URL: `${origin}/tmdb`, STRIMI_TMDB_API_KEY: SERVICE_KEY, STRIMI_PICTURES_URL: `${origin}/pictures`,
    },
    close: () => {
      server.closeAllConnections()
      return new Promise((done) => server.close(done))
    },
  }
}
