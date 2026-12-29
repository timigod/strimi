import type { JSX } from 'solid-js'
import { icon } from './shell-icons.tsx'

export { Back } from './shell-icons.tsx'
export const Play = icon(() => <path d="M8 5.2v13.6L19 12z" fill="currentColor" />)
export const Pause = icon(() => <path d="M8.5 5.5v13M15.5 5.5v13" stroke-width="3.4" />)
export const Rewind = icon(() => <><path d="M4.5 9.2A8.2 8.2 0 1 1 3.8 13" /><path d="M4 4.6v4.8h4.8" /><Ten /></>)
export const Forward = icon(() => <><path d="M19.5 9.2a8.2 8.2 0 1 0 .7 3.8" /><path d="M20 4.6v4.8h-4.8" /><Ten /></>)
export const Captions = icon(() => <><rect x="3" y="5" width="18" height="14" rx="2.4" /><path d="M7 11.5h4M14 11.5h3M7 15h2.5M12.5 15H17" /></>)
export const Quality = icon(() => <><path d="M4 7.5h9M17.5 7.5H20M4 16.5h2.5M11 16.5h9" /><circle cx="15.2" cy="7.5" r="2.2" /><circle cx="8.8" cy="16.5" r="2.2" /></>)
const Speaker = () => <path d="M3 9h4l5-4v14l-5-4H3z" />
export const Volume = icon(() => <><Speaker /><path d="M16 9a5 5 0 0 1 0 6m3-9a9 9 0 0 1 0 12" /></>)
export const Muted = icon(() => <><Speaker /><path d="m16 10 5 5m0-5-5 5" /></>)
export const AirPlay = icon(() => <path d="M6 17H3V4h18v13h-3M6 21l6-7 6 7z" />)
export const Expand = icon(() => <path d="M4 9V4.5h4.5M15.5 4.5H20V9M20 15v4.5h-4.5M8.5 19.5H4V15" />)

export const Next = icon(() => <path d="m9.5 5 7 7-7 7" />)
export const Close = icon(() => <path d="m6.5 6.5 11 11M17.5 6.5l-11 11" />)
export const Check = icon(() => <path d="m5 12.5 4.6 4.7L19 7.5" stroke-width="2.4" />)
export const Plus = icon(() => <path d="M12 5v14M5 12h14" />)
export const Bell = icon(() => <><path d="M6.5 16.5V11a5.5 5.5 0 0 1 11 0v5.5L19 18.5H5z" /><path d="M10.3 21h3.4" /></>)
export const Share = icon(() => <><path d="M12 14V3.5M8 7.2l4-3.9 4 3.9" /><path d="M7.5 11H6v9h12v-9h-1.5" /></>)
export const Film = icon(() => <><rect x="3.5" y="5" width="17" height="14" rx="2" /><path d="m10.3 9.3 4.4 2.7-4.4 2.7z" fill="currentColor" /></>)
export const Diary = icon(() => <><path d="M6 3.5h11.5a1 1 0 0 1 1 1v15a1 1 0 0 1-1 1H6z" /><path d="M9 3.5v17M12.3 8.5h3M12.3 12h3" /></>)
export const Bin = icon(() => <path d="M5 7h14M9.5 7V4.5h5V7M7 7l.8 12.5h8.4L17 7M10.5 10.5v5.5M13.5 10.5v5.5" />)
export const Again = icon(() => <><path d="M19 12a7 7 0 1 1-2-4.9" /><path d="M17.4 3.4v4h-4" /></>)
export const Copy = icon(() => <><rect x="8.5" y="8.5" width="11" height="11.5" rx="2" /><path d="M15.5 8.5V6a2 2 0 0 0-2-2H6.5a2 2 0 0 0-2 2v7.5a2 2 0 0 0 2 2h2" /></>)
export const Key = icon(() => <><circle cx="8" cy="8" r="4.8" /><path d="m11.5 11.5 9 9M17 17l2.6-2.6" /></>)
export const Phone = icon(() => <><rect x="7" y="3" width="10" height="18" rx="2.2" /><path d="M11 18h2" /></>)
export const Heart = icon(() => <path d="M12 19.5S4 14.8 4 9.3A4.2 4.2 0 0 1 12 7.4a4.2 4.2 0 0 1 8 1.9c0 5.5-8 10.2-8 10.2z" />)
export const Star = (): JSX.Element => (
  <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="m12 3 2.7 5.8 6.3.8-4.6 4.4 1.2 6.3L12 17.2l-5.6 3.1L7.6 14 3 9.6l6.3-.8z" /></svg>
)

function Ten(): JSX.Element {
  return (
    <text x="12" y="16" font-size="7.6" font-weight="700" text-anchor="middle" fill="currentColor" stroke="none">
      10
    </text>
  )
}
