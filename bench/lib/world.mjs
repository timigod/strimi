/**
 * Made-up films and shows: what is in the library, what could be asked for, and
 * what has been written about them. Both stand-ins read them from here.
 */
import { ensureArt, SCENES } from '../fixtures/art.mjs'

const TICKS = 10_000_000
const DAY = 86_400_000
const ago = (days) => new Date(Date.now() - days * DAY).toISOString().replace('Z', '0000Z')
const ahead = (days) => new Date(Date.now() + days * DAY).toISOString().slice(0, 10)

export { ensureArt, SCENES }
export const slug = (name) => name.toLowerCase().replaceAll(/[^a-z]+/g, '-')

const DRAMA = { id: 18, name: 'Drama' }
const MYSTERY = { id: 9648, name: 'Mystery' }
const SCIFI = { id: 878, name: 'Science Fiction' }
const COMEDY = { id: 35, name: 'Comedy' }
const FAMILY = { id: 10751, name: 'Family' }
const THRILLER = { id: 53, name: 'Thriller' }
export const GENRES = [COMEDY, DRAMA, FAMILY, MYSTERY, SCIFI, THRILLER]

/**
 * `scores` are Metacritic's and Rotten Tomatoes'. `here` is how many days ago
 * it came to the library. `runtime` is what the catalog says, in minutes: the
 * files themselves are all the same 24 seconds. `by` is who asked for it.
 */
const film = (id, name, year, runtime, genres, scores, overview, more) => ({
  kind: 'movie', id, name, runtime, genres, scores, overview, released: `${year}-0${1 + id % 9}-14`, ...more,
})
const show = (id, name, year, genres, scores, overview, seasons, more) => ({
  kind: 'tv', id, name, runtime: 48, genres, scores, overview, seasons, released: `${year}-0${1 + id % 9}-02`, ...more,
})

const NIGHT_FERRY = ['Cast Off', 'Second Bell', 'Dead Reckoning', 'Ballast', 'The Stowaway', 'Fog Signal', 'Lee Shore', 'All Fast']
const SMALL_HOURS = ['The Night Shift', 'Vending', 'A Taxi for Nobody', 'Lost Property', 'First Bus']

export const FILMS = [
  film(9001, 'Harbour Lights', 2024, 112, [DRAMA, MYSTERY], [84, 93], 'A lighthouse keeper logs a ship that sank forty years ago.', { by: 'ada', here: 1, tagline: 'Some ships still answer.' }),
  film(9002, 'Paper Satellites', 2023, 97, [DRAMA, SCIFI], [77, 88], 'Two sisters build a radio and hear their own street.', { by: 'ada', here: 9 }),
  film(9003, 'The Long Orchard', 2021, 128, [DRAMA, FAMILY], [71, 79], 'One harvest, one farm, four versions of the same day.', { here: 4 }),
  film(9004, 'Nine Quiet Rooms', 2025, 104, [MYSTERY, THRILLER], [68, 81], 'A hotel clerk notices that room nine is always booked.', { here: 2 }),
  film(9005, 'Salt and Signal', 2022, 91, [DRAMA], [80, 90], 'An island loses its phone line and finds its voice.', { here: 30 }),
  film(9006, 'A Map of Tuesday', 2020, 118, [THRILLER], [49, 55], 'A courier has until midnight to undo one delivery.', { here: 44 }),
  film(9007, 'Northbound, Slowly', 2026, 122, [DRAMA], [88, 96], 'The last sleeper train leaves with eleven passengers.', { by: 'ben', here: 6 }),
  film(9008, 'Copper Weather', 2019, 109, [DRAMA], [undefined, 74], 'A storm chaser goes home to a town that never has rain.', { here: 80 }),
  film(9021, 'The Glass Meadow', 2025, 101, [FAMILY], [73, 85], 'A beekeeper teaches a runaway robot to be still.'),
  film(9022, 'Red Line Home', 2026, 94, [THRILLER], [62, 70], 'The last train of the night will not stop where it should.', { by: 'timi', order: 'searching' }),
  film(9023, 'The Understudy', 2024, 115, [THRILLER, DRAMA], [79, 91], 'She has learned every line. Tonight the lead does not come.', { by: 'ben', order: 'missing' }),
  film(9024, 'Lanterns over Osei', undefined, 130, [DRAMA, FAMILY], undefined, 'A festival, a flood, and one boat to hold everybody.', { by: 'timi', released: ahead(43), order: 'searching' }),
  film(9025, 'Second Summer', 2023, 99, [COMEDY], [75, 82], 'Two widowers rent the same beach house by mistake.', { by: 'ada', order: 'downloading' }),
  film(9026, 'The Cartographer', 2022, 137, [DRAMA], [82, 87], 'He is paid to draw a border. Nobody has asked who lives on it.'),
]
export const SHOWS = [
  show(9101, 'Night Ferry', 2026, [DRAMA, MYSTERY], [83, 94], 'The night crew of a ferry keeps finding one passenger too many.', [
    { number: 1, episodes: NIGHT_FERRY, here: 3 },
    { number: 2, episodes: NIGHT_FERRY.map((name) => `${name}, Again`), here: 0, released: ahead(120) },
  ], { by: 'timi', here: 0, tagline: 'Count them again.' }),
  show(9102, 'Small Hours', 2024, [COMEDY, DRAMA], [70, 86], 'Everybody who is awake at four in the morning, one at a time.', [
    { number: 1, episodes: SMALL_HOURS, here: 0 },
    { number: 2, episodes: SMALL_HOURS, here: 1 },
  ], { here: 12 }),
  show(9103, 'Winter Frequency', 2025, [SCIFI, MYSTERY], [78, 89], 'A weather station in the far north picks up a broadcast from next winter.', [
    { number: 1, episodes: ['Static', 'Whiteout', 'The Long Wave', 'Call Sign', 'Thaw', 'Carrier', 'Dead Air', 'Sign Off'], here: 2 },
  ], { by: 'ada', here: 0.5, order: 'downloading' }),
  show(9104, 'Orbit of Small Things', 2025, [SCIFI, FAMILY], [86, 95], 'A cleaner on a space station looks after what the crew forgets.', [
    { number: 1, episodes: ['Dust', 'A Loose Screw', 'Window Seat', 'Laundry Day', 'Re-entry', 'Splash'], here: 0 },
  ]),
]
export const TITLES = [...FILMS, ...SHOWS]
const isHere = (title) => title.here !== undefined

const padded = (letter, number) => `${letter}${String(number).padStart(31, '0')}`
const MEDIA = 'a1b2c3d4e5f60718293a4b5c6d7e8f90'
const common = (title) => ({
  Name: title.name, ProductionYear: Number(title.released.slice(0, 4)), Overview: title.overview,
  ProviderIds: { Tmdb: String(title.id) }, DateCreated: ago(title.here),
  ImageTags: { Primary: 'p' }, BackdropImageTags: ['b'],
})
const playable = {
  RunTimeTicks: 24 * TICKS,
  Trickplay: { [MEDIA]: { 160: { Width: 160, Height: 90, TileWidth: 4, TileHeight: 3, ThumbnailCount: 12, Interval: 2000 } } },
}
const films = FILMS.filter(isHere).map((title) => ({ Id: padded('f', title.id - 9000), Type: 'Movie', ...common(title), ...playable }))
const seriesId = (title) => padded('a', title.id - 9100)
const series = SHOWS.filter(isHere).map((title) => ({ Id: seriesId(title), Type: 'Series', ...common(title) }))
const seasons = SHOWS.filter(isHere).flatMap((title) => title.seasons.filter((season) => season.here > 0).map((season) => ({
  Id: padded('b', (title.id - 9100) * 100 + season.number), Name: `Season ${season.number}`, Type: 'Season', SeriesId: seriesId(title), SeriesName: title.name,
  IndexNumber: season.number, ImageTags: {}, BackdropImageTags: [],
})))
const STORY = [
  'The ferry leaves on time, with one more on board than it has tickets for.',
  'Somebody rings the bell on a deck that has been locked since spring.',
  'The compass and the coast do not agree, and only one of them is lying.',
  'A new nurse learns who comes in at four in the morning, and why.',
  'The station records a storm that has not happened yet.',
  'Nobody can see the mast. Something outside is knocking on it.',
]
let made = 0
const episodes = SHOWS.filter(isHere).flatMap((title) => title.seasons.flatMap((season) => season.episodes.slice(0, season.here).map((name, index) => {
  made += 1
  return {
    Id: padded('e', made), Name: name, Type: 'Episode', SeriesName: title.name, SeriesId: seriesId(title),
    SeasonId: padded('b', (title.id - 9100) * 100 + season.number), ParentIndexNumber: season.number, IndexNumber: index + 1,
    ProductionYear: Number(title.released.slice(0, 4)), DateCreated: ago(title.here), Overview: STORY[(made - 1) % STORY.length],
    PremiereDate: `${title.released}T00:00:00.0000000Z`, ImageTags: { Primary: 'p' }, BackdropImageTags: [],
    ParentBackdropItemId: seriesId(title), ParentBackdropImageTags: ['b'], ...playable,
  }
})))
/** Films first, then episodes: checks find their titles by where they stand. */
export const ITEMS = [...films, ...episodes]
export const LIBRARY = [...ITEMS, ...series, ...seasons]

/** The picture of an item on the media server, or of a path the catalog gave out. */
export function pictureOf(item, kind) {
  if (!item) return undefined
  const name = slug(item.SeriesName ?? item.Name).replace(/-$/, '')
  if (item.Type === 'Episode') return `${name}-still-${(item.IndexNumber - 1) % 8 + 1}.jpg`
  return `${name}-${kind === 'Primary' ? 'poster' : 'backdrop'}.jpg`
}
const file = (title, kind) => `/${slug(title.name)}-${kind}.jpg`

const CAST = [['Ida Moss', 'Rae'], ['Tomas Okafor', 'The Keeper'], ['Lin Haddad', 'Sela'], ['Per Aalto', 'Mr Vance'], ['June Abara', 'Dot'], ['Wes Harlan', 'The Voice']]

/** One title the way a catalog tells it. `more` is what only a page of its own has. */
export function told(title, more = false) {
  const isFilm = title.kind === 'movie'
  const brief = {
    id: title.id, mediaType: title.kind, overview: title.overview, genreIds: title.genres.map((genre) => genre.id),
    posterPath: file(title, 'poster'), backdropPath: file(title, 'backdrop'),
    ...(isFilm ? { title: title.name, releaseDate: title.released } : { name: title.name, firstAirDate: title.released }),
  }
  if (!more) return brief
  return {
    ...brief, tagline: title.tagline ?? '', genres: title.genres, status: isFilm ? 'Released' : 'Returning Series',
    ...(isFilm ? { runtime: title.runtime } : { episodeRunTime: [title.runtime] }),
    credits: { cast: CAST.map(([name, character]) => ({ name, character })) },
    relatedVideos: [{ site: 'YouTube', key: `trailer-${title.id}`, type: 'Trailer' }],
    ...(!isFilm && { seasons: title.seasons.map((season) => ({
      seasonNumber: season.number, name: `Season ${season.number}`, episodeCount: season.episodes.length, airDate: season.released ?? title.released,
    })) }),
  }
}

/**
 * What the critics wrote, with one quote that gives the end away. Rotten
 * Tomatoes says when in words, and the bridge passes them on as they are.
 */
export function criticsOf(title, season) {
  const [metacritic, tomatoes] = title.scores ?? []
  const link = `https://example.com/${slug(title.name)}`
  const row = (score, tier, sentiment, publication, author, quote, more) => ({ score, tier, sentiment, publication, author, quote, date: '2026-10-02', url: publication ? `${link}/${slug(publication)}` : link, spoiler: false, ...more })
  const none = { status: 'empty', critics: [], audience: [], url: link }
  const which = title.kind === 'tv' ? { season: season ?? 1, availableSeasons: title.seasons.filter((one) => !one.released).map((one) => one.number) } : {}
  return {
    metacritic: metacritic === undefined ? none : {
      status: 'ok', url: link, ...which,
      critics: [
        row(metacritic + 6, 'positive', 'POSITIVE', 'The Evening Reel', 'Nadia Frost', `${title.name} is patient, strange and quietly thrilling. It trusts you to keep up.`),
        row(60, 'mixed', undefined, 'Slow Cinema Weekly', 'Hugh Balint', 'Beautiful to look at, and twenty minutes too long.'),
      ],
      audience: [row(9, 'positive', 'POSITIVE', undefined, 'lampkeeper', 'I went in knowing nothing. Do the same.')],
    },
    rottenTomatoes: tomatoes === undefined ? none : {
      status: 'ok', url: link, ...which, consensus: `Carried by its cast and a wonderful sense of place, ${title.name} rewards a quiet evening.`,
      critics: [
        row(undefined, undefined, 'POSITIVE', 'Northern Post', 'Aline Duarte', 'The best use of silence in a film this year.', { rating: '4.5/5', topCritic: true, date: 'Yesterday' }),
        row(undefined, undefined, 'NEGATIVE', 'Frame by Frame', 'Otis Reed', 'All mood. I kept waiting for the story to turn up.', { rating: '2/5', date: 'Dec 3, 2026' }),
      ],
      audience: [row(4.5, 'positive', 'POSITIVE', undefined, 'Maren', 'When it turns out he was the passenger all along, I gasped.', { spoiler: true, verified: true })],
    },
  }
}

export const WRITTEN = [
  { id: 'r1', author: 'seafan', content: 'Watched it twice in a week. The sound alone is worth it, so use good headphones if you can.', created_at: '2026-09-04T10:00:00Z', author_details: { rating: 9 }, url: 'https://example.com/r1' },
  { id: 'r2', author: 'hollis.k', content: 'It takes its time. If you let it, it stays with you for days.', created_at: '2026-08-19T10:00:00Z', author_details: { rating: 7 }, url: 'https://example.com/r2' },
]
