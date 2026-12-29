import '../styles/forms.css'
import '../styles/subtitles.css'
import { MAX_LIFT, SUBTITLE_SIZES, subtitleVariables } from '@strimi/core/subtitles'
import type { Cue, SubtitleBackdrop, SubtitleStyle, SubtitleWeight } from '@strimi/core/subtitles'
import { For } from 'solid-js'
import type { JSX } from 'solid-js'
import { changePreferences, preferences } from '../store.ts'
import { Segments } from './parts.tsx'

/** Draws captions as text. Nothing from a file is ever used as markup. */
export function SubtitleStage(props: { cues: readonly Cue[]; height: number; place: 'over-picture' | 'preview' }): JSX.Element {
  return (
    <div
      class={`subtitle-stage ${props.place}`}
      data-backdrop={preferences().subtitles.backdrop}
      style={subtitleVariables(preferences().subtitles, props.height)}
    >
      <For each={props.cues}>
        {(cue) => (
          <For each={cue.lines}>
            {(line) => (
              <p>
                <For each={line}>
                  {(span) => <span classList={{ italic: span.italic, bold: span.bold }}>{span.text}</span>}
                </For>
              </p>
            )}
          </For>
        )}
      </For>
    </div>
  )
}

const SIZES = SUBTITLE_SIZES.map((size) => [size, size] as const)
const WEIGHTS = [['regular', 'Regular'], ['bold', 'Bold']] as const satisfies [SubtitleWeight, string][]
const BACKDROPS = [['shadow', 'Shadow'], ['pill', 'Box']] as const satisfies [SubtitleBackdrop, string][]

export function SubtitleControls(props: { name: string }): JSX.Element {
  const change = (part: Partial<SubtitleStyle>): void =>
    changePreferences((draft) => ({ ...draft, subtitles: { ...draft.subtitles, ...part } }))
  return (
    <>
      <Segments legend="Size" name={`${props.name}-size`} options={SIZES} value={preferences().subtitles.size} onChange={(size) => change({ size })} />
      <Segments half legend="Weight" name={`${props.name}-weight`} options={WEIGHTS} value={preferences().subtitles.weight} onChange={(weight) => change({ weight })} />
      <Segments half legend="Behind the words" name={`${props.name}-backdrop`} options={BACKDROPS} value={preferences().subtitles.backdrop} onChange={(backdrop) => change({ backdrop })} />
      <label class="field">
        <span>Height</span>
        <input class="range" type="range" min="0" max={MAX_LIFT} value={preferences().subtitles.lift} onInput={(event) => change({ lift: event.currentTarget.valueAsNumber })} />
      </label>
    </>
  )
}
