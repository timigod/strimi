import fall from '../art/the-glass-meadow-poster.webp'
import ferryPoster from '../art/night-ferry-poster.webp'
import ferryWide from '../art/night-ferry-wide.webp'
import harbourPoster from '../art/harbour-lights-poster.webp'
import harbourWide from '../art/harbour-lights-wide.webp'
import copper from '../art/copper-weather-poster.webp'
import lanterns from '../art/lanterns-over-osei-poster.webp'
import northbound from '../art/northbound-slowly-poster.webp'
import northboundWide from '../art/northbound-slowly-wide.webp'
import orbit from '../art/orbit-of-small-things-poster.webp'
import orchard from '../art/the-long-orchard-poster.webp'
import pier from '../art/the-pier-wide.webp'
import rooms from '../art/nine-quiet-rooms-poster.webp'
import salt from '../art/salt-and-signal-poster.webp'
import satellites from '../art/paper-satellites-poster.webp'
import satellitesWide from '../art/paper-satellites-wide.webp'
import tuesday from '../art/a-map-of-tuesday-poster.webp'
import winter from '../art/winter-frequency-poster.webp'
import winterWide from '../art/winter-frequency-wide.webp'

/** These sample titles do not exist. `scripts/art.mjs` draws their artwork. */
export const POSTER = {
  'Night Ferry': ferryPoster, 'Harbour Lights': harbourPoster, 'Paper Satellites': satellites, 'Winter Frequency': winter,
  'Copper Weather': copper, 'The Long Orchard': orchard, 'Northbound, Slowly': northbound, 'Nine Quiet Rooms': rooms,
  'Orbit of Small Things': orbit, 'Lanterns over Osei': lanterns, 'A Map of Tuesday': tuesday, 'The Glass Meadow': fall, 'Salt and Signal': salt,
}
export type Title = keyof typeof POSTER

export const WIDE = {
  'Night Ferry': ferryWide, 'Harbour Lights': harbourWide, 'Paper Satellites': satellitesWide, 'Northbound, Slowly': northboundWide, 'Winter Frequency': winterWide, pier,
}
