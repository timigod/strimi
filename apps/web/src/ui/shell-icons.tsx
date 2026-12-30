import type { JSX } from 'solid-js'

export const icon = (body: () => JSX.Element) => () => (
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    {body()}
  </svg>
)

export const Key = icon(() => <><circle cx="8" cy="8" r="4.8" /><path d="m11.5 11.5 9 9M17 17l2.6-2.6" /></>)
export const Home = icon(() => <path d="M4 10.5 12 4l8 6.5V19a1 1 0 0 1-1 1h-4.5v-5.5h-5V20H5a1 1 0 0 1-1-1z" />)
export const Browse = icon(() => <><circle cx="11" cy="11" r="6.5" /><path d="m16 16 4.5 4.5" /></>)
export const Library = icon(() => <><path d="M5 4.5v15M10 4.5v15" /><path d="m14.2 5.3 4.6 13.8" /></>)
export const Connect = icon(() => <><rect x="3" y="5" width="18" height="12" rx="2" /><path d="M8.5 20.5h7" /></>)
export const You = icon(() => <><circle cx="12" cy="8.2" r="3.7" /><path d="M4.8 20a7.3 7.3 0 0 1 14.4 0" /></>)
export const Back = icon(() => <path d="m14.5 5-7 7 7 7" />)

/** The sculpted cinema aperture thrown on the wall. */
export const Mark = (): JSX.Element => (
  <svg class="mark" viewBox="0 0 32 26" fill="currentColor" aria-hidden="true">
    <path d="M1 11.7V5.6C1 2.7 3 1 6 1h25c-4.7 2.8-13.5 4.9-26.2 7-2.5.4-3.8 1.5-3.8 3.7ZM1 14.3v6.1c0 2.9 2 4.6 5 4.6h25c-4.7-2.8-13.5-4.9-26.2-7-2.5-.4-3.8-1.5-3.8-3.7Z" />
  </svg>
)
