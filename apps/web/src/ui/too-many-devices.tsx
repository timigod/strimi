import { For, onMount } from 'solid-js'
import type { JSX } from 'solid-js'
import { DeviceLine } from './devices.tsx'
import type { Device } from './devices.tsx'
import { Dialog } from './dialog.tsx'
import type { DialogHandle } from './dialog.tsx'
import type { Full } from './entry.tsx'

export default function TooManyDevices(props: { offer: Full; busy: boolean; replace: (device: Device) => void; close: () => void }): JSX.Element {
  let sheet!: DialogHandle
  onMount(() => sheet.open())
  return (
    <Dialog onClose={props.close} label="Too many devices" ref={(handle) => (sheet = handle)}>
      <p>You can be on {props.offer.limit} at once. Which one should make room?</p>
      <div class="lines">
        <For each={props.offer.devices}>
          {(device) => <DeviceLine device={device}><button class="button" type="button" disabled={props.busy} aria-label={`Sign out ${device.name}`} onClick={() => { sheet.close(); props.replace(device) }}>Sign out</button></DeviceLine>}
        </For>
      </div>
    </Dialog>
  )
}
