import { agoWords } from '@strimi/core/wording'
import { Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { Phone } from './icons.tsx'
import { Connect } from './shell-icons.tsx'
import '../styles/ui.css'

export interface Device {
  id: string
  kind: 'web' | 'tv'
  name: string
  seenAt: number | null
  current: boolean
  /** An app sign-in that more than one TV may be using. */
  shared?: boolean
}

export const seconds = (): number => Math.floor(Date.now() / 1000)

/** One device, and what can be done about it. */
export function DeviceLine(props: { device: Device; children?: JSX.Element }): JSX.Element {
  return (
    <div class="line with-glyph">
      <span class="line-glyph">{props.device.kind === 'tv' ? <Connect /> : <Phone />}</span>
      <span class="what">
        <b>{props.device.name}</b>
        <span><Show when={!props.device.current} fallback="This device">{props.device.seenAt ? agoWords(props.device.seenAt, seconds()) : ''}</Show></span>
      </span>
      {props.children}
    </div>
  )
}
