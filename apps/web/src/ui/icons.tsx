import type { JSX } from 'solid-js'

const icon = (body: () => JSX.Element) => () => (
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    {body()}
  </svg>
)

export const Home = icon(() => <path d="M4 10.5 12 4l8 6.5V19a1 1 0 0 1-1 1h-4.5v-5.5h-5V20H5a1 1 0 0 1-1-1z" />)
export const Browse = icon(() => <><circle cx="11" cy="11" r="6.5" /><path d="m16 16 4.5 4.5" /></>)
export const Library = icon(() => <><path d="M5 4.5v15M10 4.5v15" /><path d="m14.2 5.3 4.6 13.8" /></>)
export const Connect = icon(() => <><rect x="3" y="5" width="13" height="10" rx="1.6" /><path d="M7 19h5" /><rect x="17" y="10" width="4.5" height="9" rx="1.2" /></>)
export const You = icon(() => <><circle cx="12" cy="8.2" r="3.7" /><path d="M4.8 20a7.3 7.3 0 0 1 14.4 0" /></>)
export const Play = icon(() => <path d="M8 5.2v13.6L19 12z" fill="currentColor" />)
export const Pause = icon(() => <path d="M8.5 5.5v13M15.5 5.5v13" stroke-width="3.4" />)
export const Back = icon(() => <path d="m14.5 5-7 7 7 7" />)
export const Rewind = icon(() => <><path d="M4.5 9.2A8.2 8.2 0 1 1 3.8 13" /><path d="M4 4.6v4.8h4.8" /><Ten /></>)
export const Forward = icon(() => <><path d="M19.5 9.2a8.2 8.2 0 1 0 .7 3.8" /><path d="M20 4.6v4.8h-4.8" /><Ten /></>)
export const Captions = icon(() => <><rect x="3" y="5" width="18" height="14" rx="2.4" /><path d="M7 11.5h4M14 11.5h3M7 15h2.5M12.5 15H17" /></>)
export const Quality = icon(() => <><path d="M4 7.5h9M17.5 7.5H20M4 16.5h2.5M11 16.5h9" /><circle cx="15.2" cy="7.5" r="2.2" /><circle cx="8.8" cy="16.5" r="2.2" /></>)
export const Expand = icon(() => <path d="M4 9V4.5h4.5M15.5 4.5H20V9M20 15v4.5h-4.5M8.5 19.5H4V15" />)

function Ten(): JSX.Element {
  return (
    <text x="12" y="16" font-size="7.6" font-weight="700" text-anchor="middle" fill="currentColor" stroke="none">
      10
    </text>
  )
}
