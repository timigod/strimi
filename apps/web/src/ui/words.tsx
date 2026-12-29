import { boldParts } from '@strimi/core/wording'
import { For } from 'solid-js'
import type { JSX } from 'solid-js'

/** Text in which the thing to press is bold. */
export const Words = (props: { text: string }): JSX.Element => (
  <For each={boldParts(props.text)}>{(part) => (part.bold ? <b>{part.text}</b> : part.text)}</For>
)
