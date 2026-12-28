/**
 * A media server for the checks. It speaks the routes Strimi uses, insists on
 * its token, and puts that token in every playlist the way a real one does.
 * It does not encode: it picks one of three streams made beforehand.
 */
import fs from 'node:fs/promises'
import http from 'node:http'
import path from 'node:path'
import { ensureFixtures } from '../fixtures/generate.mjs'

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

const film = (number, name, year, overview) => ({
  Id: `f${String(number).padStart(31, '0')}`, Name: name, Type: 'Movie', ProductionYear: year, Overview: overview,
})
const episode = (number, series, season, index, name) => ({
  Id: `e${String(number).padStart(31, '0')}`, Name: name, Type: 'Episode', SeriesName: series,
  ParentIndexNumber: season, IndexNumber: index, ProductionYear: 2026,
})
export const ITEMS = [
  film(1, 'Harbour Lights', 2024, 'A lighthouse keeper logs a ship that sank forty years ago.'),
  film(2, 'Paper Satellites', 2023, 'Two sisters build a radio and hear their own street.'),
  film(3, 'The Long Orchard', 2021, 'One harvest, one farm, four versions of the same day.'),
  film(4, 'Nine Quiet Rooms', 2025, 'A hotel clerk notices that room nine is always booked.'),
  film(5, 'Salt and Signal', 2022, 'An island loses its phone line and finds its voice.'),
  film(6, 'A Map of Tuesday', 2020, 'A courier has until midnight to undo one delivery.'),
  film(7, 'Northbound, Slowly', 2026, 'The last sleeper train leaves with eleven passengers.'),
  film(8, 'Copper Weather', 2019, 'A storm chaser goes home to a town that never has rain.'),
  episode(1, 'Night Ferry', 1, 1, 'Cast Off'),
  episode(2, 'Night Ferry', 1, 2, 'Second Bell'),
  episode(3, 'Night Ferry', 1, 3, 'Dead Reckoning'),
  episode(4, 'Small Hours', 2, 1, 'The Night Shift'),
].map((item) => ({
  ...item,
  RunTimeTicks: 24 * TICKS,
  Trickplay: { [SOURCE]: { 160: { Width: 160, Height: 90, TileWidth: 4, TileHeight: 3, ThumbnailCount: 12, Interval: 2000 } } },
}))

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
  { Type: 'Audio', Codec: 'aac', Language: 'eng', Title: 'GRP Commentary', Channels: 2, DisplayTitle: 'GRP Commentary - English - AAC - Stereo' },
  { Type: 'Audio', Codec: 'eac3', Language: 'eng', Title: 'GRP', Channels: 6, DisplayTitle: 'GRP - English - Dolby Digital Plus - 5.1' },
  ...Object.entries(LANGUAGES).map(([code, name]) => ({
    Type: 'Subtitle', Codec: 'subrip', Language: code, Title: `GRP | ${code.toUpperCase()}`, IsDefault: code === 'tae', DisplayTitle: `GRP | ${code.toUpperCase()} - ${name} - SUBRIP`,
  })),
  { Type: 'Subtitle', Codec: 'ass', Language: 'eng', Title: 'GRP', DisplayTitle: 'GRP - English - ASS' },
  { Type: 'Subtitle', Codec: 'subrip', Language: 'eng', Title: 'GRP', DisplayTitle: 'GRP - English - SUBRIP' },
].map((stream, index) => ({ Index: index, ...stream }))
const PICTURE = Buffer.from('/9j/2wBDAAEBAQ==', 'base64')

export async function startMediaServer({ port = 0 } = {}) {
  const dir = await ensureFixtures()
  /**
   * What was asked for. The names of all headers are kept, and none of their
   * values, because the token is one of them.
   * @type {{method: string, url: URL, cookie?: string, range?: string, headerNames: string[], status: number}[]}
   */
  const requests = []
  const stops = []
  /** What was said about players: which of the three calls, from which device, and the body. */
  const reports = []
  /** What each viewer has seen, by viewer and title. */
  const places = new Map()
  const placeOf = (viewer, id) => places.get(`${viewer} ${id}`) ?? { PlaybackPositionTicks: 0, Played: false }
  const setPlace = (viewer, id, change) => places.set(`${viewer} ${id}`, { ...placeOf(viewer, id), ...change })
  let plays = 0
  /** `slowFor` is the one viewer whose encodings take eleven seconds to begin. `hostile` answers every request for media the way a page would be sent. */
  const settings = { segmentDelayMs: 0, slowFor: undefined, hostile: false, broken: false }

  const server = http.createServer(async (request, response) => {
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
      if (url.pathname === '/Items') {
        const ids = query.get('ids')
        return json({ Items: ids ? ITEMS.filter((item) => item.Id === ids) : ITEMS })
      }
      // A key belongs to nobody, so there is no `Me`.
      if (url.pathname === '/Users/Me') return send(400, '')
      if (parts[0] === 'Users' && parts.length === 2) return parts[1].startsWith('jf-') ? json({ Id: parts[1] }) : send(404, '')
      if (parts[0] === 'Users' && parts[2] === 'Items') {
        const item = [...ITEMS, UNLISTED, RELEASE].find((one) => one.Id === parts[3])
        return item ? json({ ...item, UserData: placeOf(parts[1], item.Id) }) : send(404, '')
      }
      if (parts[0] === 'Sessions' && parts[1] === 'Playing' && request.method === 'POST') {
        reports.push({ step: parts[2] ?? 'Start', device, viewer: query.get('userId'), ...await sent() })
        return send(204, '')
      }
      if (parts[0] === 'UserItems' && parts[2] === 'UserData' && request.method === 'POST') {
        setPlace(query.get('userId'), parts[1], await sent())
        return json(placeOf(query.get('userId'), parts[1]))
      }
      if (parts[0] === 'Items' && parts[2] === 'Images') return send(200, PICTURE, 'image/jpeg')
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
    placeOf,
    setPlace,
    /** The play sessions one viewer was given, oldest first. */
    playsOf: (viewer) => requests.filter((one) => one.play && one.viewer === viewer).map((one) => one.play),
    settings,
    close: () => {
      server.closeAllConnections()
      return new Promise((done) => server.close(done))
    },
  }
}
