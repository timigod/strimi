/**
 * A media server for the checks. It speaks the routes Strimi uses, insists on
 * its token, and puts that token in every playlist the way a real one does.
 * It does not encode: it picks one of three streams made beforehand.
 */
import fs from 'node:fs/promises'
import http from 'node:http'
import path from 'node:path'
import { ensureFixtures } from '../fixtures/generate.mjs'
import { ensureArt, ITEMS, LIBRARY, pictureOf } from './world.mjs'

export const MEDIA_TOKEN = 'bench-media-token-41c7'
const SOURCE = 'a1b2c3d4e5f60718293a4b5c6d7e8f90'
/** Encoded on purpose: a proxy that decodes or encodes it again is caught. */
export const TAG = 'a%20b%2Bc%3Fd%26e'
const TICKS = 10_000_000
const TYPES = { ts: 'video/mp2t', jpg: 'image/jpeg', ttf: 'font/ttf', vtt: 'text/vtt', ass: 'text/x-ssa' }

const HOSTILE = {
  'Content-Type': 'text/html; x=font', 'Content-Security-Policy': "script-src 'unsafe-inline'", 'X-Powered-By': 'media', 'X-Application': 'media',
  Server: 'media', Via: '1.1 media', Refresh: '0;url=/app', Link: '</app>; rel=preload', 'X-Response-Time-ms': '1',
}

const episode = (number, series, season, index, name) => ({
  Id: `e${String(number).padStart(31, '0')}`, Name: name, Type: 'Episode', SeriesName: series, SeriesId: undefined, ImageTags: {},
  ParentIndexNumber: season, IndexNumber: index, ProductionYear: 2026,
})

const STREAMS = [
  { Index: 0, Type: 'Video', Codec: 'h264' },
  { Index: 1, Type: 'Audio', Codec: 'aac', Language: 'eng', DisplayTitle: 'English' },
  { Index: 2, Type: 'Audio', Codec: 'aac', Language: 'fra', DisplayTitle: 'French' },
  { Index: 3, Type: 'Subtitle', Codec: 'subrip', Language: 'eng', DisplayTitle: 'English' },
  { Index: 4, Type: 'Subtitle', Codec: 'ass', Language: 'eng', DisplayTitle: 'English, styled' },
  { Index: 5, Type: 'Subtitle', Codec: 'PGSSUB', Language: 'eng', DisplayTitle: 'English, from the disc' },
]

/** Reachable by its address only, like everything past the end of a long list. */
export const UNLISTED = { ...ITEMS[0], ...episode(539, 'Harbour Patrol', 9, 14, 'Low Tide') }
/**
 * A file the way release groups make them: their own dub first and marked, their
 * name on everything, and subtitles in every language in no order.
 */
export const RELEASE = { ...ITEMS[0], ...episode(77, 'Harbour Patrol', 1, 1, 'Long Shadows') }
const LANGUAGES = {
  tae: 'Tariana', chi: 'Chinese', tur: 'Turkish', ara: 'Arabic', vie: 'Vietnamese', fre: 'French', ger: 'German', spa: 'Spanish', ita: 'Italian',
  por: 'Portuguese', rus: 'Russian', pol: 'Polish', dut: 'Dutch', swe: 'Swedish', nor: 'Norwegian', dan: 'Danish', fin: 'Finnish', cze: 'Czech',
  hun: 'Hungarian', rum: 'Romanian', gre: 'Greek', heb: 'Hebrew', hin: 'Hindi', tha: 'Thai', ind: 'Indonesian', may: 'Malay', kor: 'Korean', ukr: 'Ukrainian',
}
const RELEASE_STREAMS = [
  { Type: 'Video', Codec: 'hevc' },
  { Type: 'Audio', Codec: 'eac3', Language: 'tur', Title: 'GRP', Channels: 6, IsDefault: true, DisplayTitle: 'GRP - Turkish - Dolby Digital Plus + Dolby Atmos - 5.1 - Default' },
  { Type: 'Audio', Codec: 'aac', Language: 'eng', Title: 'GRP Commentary', IsCommentary: true, Channels: 2, DisplayTitle: 'GRP Commentary - English - AAC - Stereo' },
  { Type: 'Audio', Codec: 'eac3', Language: 'eng', Title: 'GRP', Channels: 6, DisplayTitle: 'GRP - English - Dolby Digital Plus - 5.1' },
  ...Object.entries(LANGUAGES).map(([code, name]) => ({
    Type: 'Subtitle', Codec: 'subrip', Language: code, LocalizedLanguage: name, Title: `GRP | ${code.toUpperCase()}`, IsDefault: code === 'tae', DisplayTitle: `GRP | ${code.toUpperCase()} - ${name} - SUBRIP`,
  })),
  { Type: 'Subtitle', Codec: 'ass', Language: 'eng', Title: 'GRP', DisplayTitle: 'GRP - English - ASS' },
  { Type: 'Subtitle', Codec: 'subrip', Language: 'eng', Title: 'GRP', DisplayTitle: 'GRP - English - SUBRIP' },
].map((stream, index) => ({ Index: index, ...stream }))

export async function startMediaServer({ port = 0, items = LIBRARY } = {}) {
  const dir = await ensureFixtures()
  const art = await ensureArt()
  /**
   * What was asked for. The names of all headers are kept, and none of their
   * values, because the token is one of them.
   * @type {{method: string, url: URL, cookie?: string, range?: string, headerNames: string[], status: number}[]}
   */
  const requests = []
  const stops = []
  /** What was said about players: which of the three calls, from which device, and the body. */
  const reports = []
  const configurations = new Map()
  /** What each viewer has seen, by viewer and title. */
  const places = new Map()
  const placeOf = (viewer, id) => places.get(`${viewer} ${id}`) ?? { PlaybackPositionTicks: 0, Played: false }
  const setPlace = (viewer, id, change) => {
    places.set(`${viewer} ${id}`, { ...placeOf(viewer, id), ...change })
    lastPlayed.set(`${viewer} ${id}`, new Date().toISOString().replace('Z', '0000Z'))
  }
  const lastPlayed = new Map()
  /** What is in the library now. Titles can be removed from it. */
  let library = items
  /** Apps on a TV, as `{ Id, LastUserId, AppName, Name, DateLastActivity }`. */
  let devices = []
  let tvs = 0
  /** A list the way one viewer sees it. A show counts its episodes, and the ones they have not seen. */
  const seenBy = (viewer, items) => {
    const rows = items.map((item) => {
      const UserData = { ...placeOf(viewer, item.Id), LastPlayedDate: lastPlayed.get(`${viewer} ${item.Id}`) }
      if (item.Type !== 'Series' && item.Type !== 'Season') return { ...item, UserData }
      const inside = library.filter((one) => one.Type === 'Episode' && (one.SeriesId === item.Id || one.SeasonId === item.Id))
      const UnplayedItemCount = inside.filter((one) => !placeOf(viewer, one.Id).Played).length
      return { ...item, RecursiveItemCount: inside.length, UserData: { ...UserData, UnplayedItemCount, Played: UnplayedItemCount === 0 } }
    })
    return { Items: rows, TotalRecordCount: rows.length }
  }
  const newest = (one, other) => String(lastPlayed.get(other) ?? '').localeCompare(String(lastPlayed.get(one) ?? ''))
  let plays = 0
  /** `slowFor` is the one viewer whose encodings take eleven seconds to begin. `hostile` answers every request for media the way a page would be sent. */
  const settings = { segmentDelayMs: 0, slowFor: undefined, hostile: false, broken: false }

  // Let the client's idle pool retire sockets first. Otherwise a new request
  // can land just as the fixture closes a connection between browser walks.
  const server = http.createServer({ keepAliveTimeout: 120_000 }, async (request, response) => {
    const url = new URL(request.url, 'http://media')
    const seen = { at: performance.now(), method: request.method, raw: request.url, url, cookie: request.headers.cookie, range: request.headers.range, headerNames: Object.keys(request.headers).sort(), status: 0 }
    requests.push(seen)
    const send = (status, body, type = 'application/json', headers = {}) => {
      seen.status = status
      const hostile = settings.hostile && parts[0] === 'Videos' && HOSTILE
      response.writeHead(status, {
        'Content-Type': type, 'Content-Length': Buffer.byteLength(body), 'Set-Cookie': 'media=1', ...headers, ...hostile,
      })
      response.end(request.method === 'HEAD' ? undefined : body)
    }
    const parts = url.pathname.split('/').filter(Boolean)
    const json = (value) => send(200, JSON.stringify(value))
    const file = async (name, type = TYPES[name.split('.').pop()]) => {
      const bytes = await fs.readFile(path.join(dir, name))
      const range = /^bytes=(?:(\d+)-(\d*)|-(\d+))$/.exec(request.headers.range ?? '')
      if (!range) return send(200, bytes, type, { 'Accept-Ranges': 'bytes' })
      const [, first, last, suffix] = range
      // `-500` asks for the last 500 bytes, or for all of a file that has fewer.
      const from = suffix === undefined ? Number(first) : Math.max(0, bytes.length - Number(suffix))
      const to = Math.min(bytes.length - 1, last ? Number(last) : Infinity)
      if (from > to) return send(416, '', type, { 'Content-Range': `bytes */${bytes.length}` })
      return send(206, bytes.subarray(from, to + 1), type, {
        'Accept-Ranges': 'bytes', 'Content-Range': `bytes ${from}-${to}/${bytes.length}`,
      })
    }

    try {
      const [, token, rest] = /^MediaBrowser Token="([^"]*)"(.*)$/.exec(request.headers.authorization ?? '') ?? []
      if (token !== MEDIA_TOKEN) return send(401, '')
      const device = /, DeviceId="([^"]+)"/.exec(rest)?.[1]
      const sent = async () => JSON.parse(Buffer.concat(await request.toArray()).toString())
      const query = url.searchParams
      if (settings.broken && parts[0] === 'Videos') return send(500, '<script>alert(1)</script>', 'text/html')
      if (request.method === 'DELETE' && url.pathname === '/Videos/ActiveEncodings') {
        stops.push({ deviceId: query.get('deviceId'), playSessionId: query.get('playSessionId') })
        return send(204, '')
      }
      const viewer = query.get('userId')
      if (url.pathname === '/Items') {
        const [ids, kinds] = ['ids', 'includeItemTypes'].map((name) => query.get(name)?.split(','))
        const found = library.filter((item) => (!ids || ids.includes(item.Id)) && (!kinds || kinds.includes(item.Type)))
        const by = query.get('sortBy') ?? ''
        if (by.startsWith('Date')) found.sort((one, other) => other.DateCreated.localeCompare(one.DateCreated))
        const result = seenBy(viewer, found)
        const start = Number(query.get('startIndex') ?? 0)
        const limit = Number(query.get('limit') ?? result.TotalRecordCount)
        return json({ ...result, StartIndex: start, Items: result.Items.slice(start, start + limit) })
      }
      if (request.method === 'DELETE' && parts[0] === 'Items') {
        const before = library.length
        library = library.filter((item) => item.Id !== parts[1] && item.SeriesId !== parts[1])
        return send(library.length < before ? 204 : 404, '')
      }
      if (url.pathname === '/UserItems/Resume') {
        const begun = library.filter((item) => placeOf(viewer, item.Id).PlaybackPositionTicks > 0)
        return json(seenBy(viewer, begun.sort((one, other) => newest(`${viewer} ${one.Id}`, `${viewer} ${other.Id}`))))
      }
      if (url.pathname === '/Shows/NextUp') {
        const only = query.get('seriesId')
        const shows = library.filter((item) => item.Type === 'Series' && (!only || item.Id === only))
        const next = shows.map((show) => {
          const all = library.filter((item) => item.Type === 'Episode' && item.SeriesId === show.Id)
          return all.some((item) => placeOf(viewer, item.Id).Played) && all.find((item) => !placeOf(viewer, item.Id).Played)
        })
        return json(seenBy(viewer, next.filter(Boolean)))
      }
      if (parts[0] === 'Shows' && (parts[2] === 'Seasons' || parts[2] === 'Episodes')) {
        const [kind, season] = [parts[2].slice(0, -1), query.get('season')]
        const theirs = library.filter((item) => item.Type === kind && item.SeriesId === parts[1])
        return json(seenBy(viewer, theirs.filter((item) => !season || item.ParentIndexNumber === Number(season))))
      }
      if (url.pathname === '/Sessions' && request.method === 'GET') return settings.sessionsDown ? send(503, '') : json([])
      if (url.pathname === '/Devices') {
        if (request.method === 'DELETE') devices = devices.filter((device) => device.Id !== query.get('id'))
        return request.method === 'DELETE' ? send(204, '') : json({ Items: devices, TotalRecordCount: devices.length })
      }
      if (url.pathname === '/QuickConnect/Authorize') return query.get('code') === '123456' ? json(true) : send(404, '')
      if (url.pathname === '/Library/Refresh') return send(204, '')
      if (url.pathname === '/System/Info') return json({})
      if (url.pathname === '/Users/New') return json({ Id: `jf-new-${requests.length}`, Policy: { IsAdministrator: false }, Configuration: {} })
      if (url.pathname === '/Users/Configuration' && request.method === 'POST') {
        configurations.set(viewer, await sent())
        return send(204, '')
      }
      if (parts[0] === 'Users' && request.method !== 'GET') return send(204, '')
      // A key belongs to nobody, so there is no `Me`.
      if (url.pathname === '/Users/Me') return send(400, '')
      if (parts[0] === 'Users' && parts.length === 2) return parts[1].startsWith('jf-') ? json({
        Id: parts[1], Name: parts[1].slice(3), Configuration: configurations.get(parts[1]) ?? { AudioLanguagePreference: 'eng' },
      }) : send(404, '')
      if (parts[0] === 'Users' && parts[2] === 'Items') {
        const item = [...library, UNLISTED, RELEASE].find((one) => one.Id === parts[3])
        return item ? json({ ...item, UserData: placeOf(parts[1], item.Id) }) : send(404, '')
      }
      if (parts[0] === 'Sessions' && parts[1] === 'Playing' && request.method === 'POST') {
        reports.push({ step: parts[2] ?? 'Start', device, viewer: query.get('userId'), ...await sent() })
        return send(204, '')
      }
      if (parts[0] === 'UserItems' && parts[2] === 'UserData' && request.method === 'POST') {
        // As the real one does: a place that comes without a date keeps the date it had.
        const [viewer, change] = [query.get('userId'), await sent()]
        const before = lastPlayed.get(`${viewer} ${parts[1]}`)
        setPlace(viewer, parts[1], change)
        const at = change.LastPlayedDate ?? before
        if (at) lastPlayed.set(`${viewer} ${parts[1]}`, at)
        return json(placeOf(query.get('userId'), parts[1]))
      }
      if (parts[0] === 'Items' && parts[2] === 'Images') {
        const picture = pictureOf(LIBRARY.find((item) => item.Id === parts[1]), parts[3])
        return picture ? send(200, await fs.readFile(path.join(art, picture)), TYPES.jpg) : send(404, '')
      }
      if (parts[0] === 'MediaSegments') {
        return json({ Items: [
          { Type: 'Intro', StartTicks: 2 * TICKS, EndTicks: 9 * TICKS },
          { Type: 'Outro', StartTicks: 20 * TICKS, EndTicks: 24 * TICKS },
        ] })
      }
      if (parts[0] === 'Items' && parts[2] === 'PlaybackInfo') {
        plays += 1
        Object.assign(seen, { viewer: query.get('userId'), play: `play${plays}` })
        return json({ PlaySessionId: `play${plays}`, MediaSources: [{
          Id: SOURCE, RunTimeTicks: 24 * TICKS, DefaultAudioStreamIndex: 1, MediaStreams: parts[1] === RELEASE.Id ? RELEASE_STREAMS : STREAMS,
          MediaAttachments: [
            { Index: 6, FileName: 'StrimiSign.ttf', MimeType: 'application/x-truetype-font' },
            { Index: 7, FileName: 'cover.jpg', MimeType: 'image/jpeg' },
            { Index: 8, FileName: 'Sign.ttf', MimeType: 'text/html; x=font' },
          ],
        }] })
      }
      if (parts[0] !== 'Videos') return send(404, '')
      if (parts[2] === 'stream' && query.get('static') === 'true' && query.get('MediaSourceId') === SOURCE) {
        return await file('high/0.ts')
      }
      if (parts[2] === 'master.m3u8') {
        query.set('ApiKey', MEDIA_TOKEN)
        const bandwidth = query.get('VideoBitrate') ?? 12_000_000
        const line = `#EXT-X-STREAM-INF:BANDWIDTH=${bandwidth},CODECS="avc1.4d401e,mp4a.40.2"`
        return send(200, `#EXTM3U\n${line}\nmain.m3u8?${query}\n`, 'application/x-mpegURL')
      }
      if (parts[2] === 'main.m3u8') {
        const burned = query.get('SubtitleStreamIndex') === '5' && query.get('SubtitleMethod') === 'Encode'
        const low = Number(query.get('VideoBitrate') ?? Infinity) < 1_500_000
        const stream = burned ? 'burned' : low ? 'low' : 'high'
        const playlist = await fs.readFile(path.join(dir, stream, 'main.m3u8'), 'utf8')
        const play = query.get('PlaySessionId')
        const text = playlist.replace(/^(\d+)\.ts$/gm, `hls1/${stream}/$1.ts?PlaySessionId=${play}&Tag=${TAG}&ApiKey=${MEDIA_TOKEN}`)
        return send(200, text, 'application/x-mpegURL')
      }
      if (parts[2] === 'hls1' && /^(high|low|burned)$/.test(parts[3]) && /^\d+\.ts$/.test(parts[4])) {
        if (parts[4] === '0.ts' && requests.some((one) => one.play === query.get('PlaySessionId') && one.viewer === settings.slowFor)) await new Promise((done) => setTimeout(done, 11_000))
        if (settings.segmentDelayMs) await new Promise((done) => setTimeout(done, settings.segmentDelayMs))
        return await file(`${parts[3]}/${parts[4]}`)
      }
      if (parts[2] === 'Trickplay' && parts[4] === '0.jpg') return await file('tiles.jpg')
      if (parts[3] === 'Subtitles') return await file(parts[6].endsWith('.ass') ? 'styled.ass' : 'captions.vtt')
      if (parts[3] === 'Attachments' && parts[4] === '6') return await file('sign.ttf')
      return send(404, '')
    } catch (error) {
      send(500, String(error), 'text/plain')
    }
  })
  await new Promise((done) => server.listen(port, '127.0.0.1', done))
  return {
    origin: `http://127.0.0.1:${server.address().port}`,
    requests,
    stops,
    reports,
    configurations,
    placeOf,
    setPlace,
    /** Signs a TV in for somebody, and for others who use the same one. */
    addDevice: (viewer, app, name, daysAgo = 0, others = []) => {
      const DateLastActivity = new Date(Date.now() - daysAgo * 86_400_000).toISOString()
      tvs += 1
      for (const LastUserId of [viewer, ...others]) devices.push({ Id: `tv-${tvs}`, LastUserId, AppName: app, Name: name, DateLastActivity })
    },
    /** The play sessions one viewer was given, oldest first. */
    playsOf: (viewer) => requests.filter((one) => one.play && one.viewer === viewer).map((one) => one.play),
    settings,
    addItems: (...rows) => { library = [...library, ...rows] },
    close: () => {
      server.closeAllConnections()
      return new Promise((done) => server.close(done))
    },
  }
}

/** Per-page fixtures for app endpoints that an older bench binary does not serve. */
export async function viewerEndpoints(page) {
  const state = { calls: [], conflict: { code: 'currently_playing' }, joined: true, refilling: false, role: 'admin', leases: [] }
  const post = (path, result) => page.route('**/api/' + path, (route) => {
    const request = route.request()
    if (request.method() !== 'POST') return route.continue()
    const body = request.postDataJSON()
    state.calls.push({ path, body })
    return route.fulfill(result(body))
  })
  const change = (path, update) => page.route('**/api/' + path, async (route) => {
    if (route.request().method() !== 'GET' && path !== 'watch/leases') return route.continue()
    const response = await route.fetch()
    const json = await response.json()
    update(json, route.request())
    await route.fulfill({ response, json })
  })
  const ok = () => ({ json: { ok: true } })
  await change('session', ({ user }) => {
    if (user) Object.assign(user, { isOwner: state.role === 'owner', isAdmin: state.role === 'admin' })
  })
  const friend = { id: 'one', name: 'Mira', isOwner: false, canManage: true, deviceLimit: 5 }
  await page.route('**/api/manage/friends', (route) => route.fulfill({ json: { friends: [friend, { ...friend, id: 'two', name: 'Jo', isOwner: true }] } }))
  await page.route('**/api/manage/invites', (route) => route.fulfill({ json: { invites: [] } }))
  await page.route('**/api/manage/friends/*/devices', (route) => route.fulfill({ json: { devices: [] } }))
  await post('manage/users/one/sign-in-code', () => ({ json: { code: 'TEST-ONLY', expiresAt: Math.floor(Date.now() / 1000) + 900 } }))
  const options = { challenge: 'AQ', user: { id: 'Ag', name: 'Mira', displayName: 'Mira' }, excludeCredentials: [] }
  await post('passkeys/add/start', () => ({ json: { ceremony: 'test', options } }))
  await post('passkeys/add/finish', ok)
  await post('media/report', ok)
  await post('media/replace', () => state.conflict ? { status: 409, json: state.conflict } : ok())
  await post('requests/cancel', () => {
    state.joined = false
    return { json: { ok: true, withdrawn: true, removed: false } }
  })
  await post('requests', () => {
    state.refilling = true
    return ok()
  })
  await page.route('**/api/requests/activity', (route) => route.fulfill({ json: {
    unwatchedLimit: 5, unwatchedCount: state.joined ? 5 : 4,
    items: [{ mediaType: 'movie', tmdbId: 9023, title: 'The Understudy', phase: 'waiting', message: 'Waiting', itemId: null,
      mine: state.joined, canCancel: false, canWithdraw: state.joined, canRetry: false },
    { mediaType: 'tv', tmdbId: 9102, title: 'Small Hours', itemId: LIBRARY.find((item) => item.Type === 'Series' && item.Name === 'Small Hours').Id,
      phase: 'searching', message: 'Looking for it', done: 0, total: 5 }],
  } }))
  await change('catalog/movie/9023', ({ request }) => Object.assign(request, { canCancel: false, canWithdraw: state.joined }))
  await change('catalog/tv/9101', ({ library, request }) => {
    Object.assign(library.seasons[0], { status: 'partial', availableCount: 3, refilling: state.refilling })
    if (state.refilling) Object.assign(request, { canCancel: true, phase: 'searching' })
  })
  await change('watch/leases', (lease, request) => {
    state.leases.push(request.postDataJSON())
    const font = lease.fonts[0]
    if (font) for (const extension of ['woff', 'woff2']) {
      lease.fonts.push({ name: 'Test.' + extension, url: font.url.replace(/ttf$/, extension) })
    }
    const japanese = lease.audio[1].selected
    Object.assign(lease.audio[1], { label: 'Japanese', language: 'jpn' })
    Object.assign(lease.subtitles[0], { label: 'Dialogue', isDefault: japanese })
    lease.subtitles.push({ ...lease.subtitles[0], index: 9, label: 'Signs', isDefault: !japanese })
  })
  return state
}
