import type { JSX } from 'solid-js'
import { encode } from 'uqr'

/** Dark on white in both themes, or cameras do not read it. */
export default function Qr(props: { text: string }): JSX.Element {
  const code = encode(props.text, { border: 2 })
  const path = code.data.flatMap((row, y) => row.map((on, x) => (on ? `M${x} ${y}h1v1h-1z` : ''))).join('')
  return (
    <svg class="qr" viewBox={`0 0 ${code.size} ${code.size}`} role="img" aria-label="QR code" shape-rendering="crispEdges">
      <path d={path} fill="#000" />
    </svg>
  )
}
