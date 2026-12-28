import type { Cue, Theme } from '@strimi/core'
import { createSignal, onCleanup, onMount } from 'solid-js'
import type { JSX } from 'solid-js'
import { changePreferences, messageOf, preferences, signOut, user } from '../store.ts'
import { Segments } from '../ui/parts.tsx'
import { SubtitleControls, SubtitleStage } from '../ui/subtitles.tsx'
import { toast } from '../ui/toasts.tsx'

const THEMES = [['dark', 'Dark'], ['light', 'Light'], ['system', 'Auto']] as const satisfies [Theme, string][]
const SAMPLE: Cue[] = [
  { startMs: 0, endMs: 1, lines: [[{ text: 'The harbour is quiet tonight.', italic: false, bold: false }]] },
]

export function You(): JSX.Element {
  const [height, setHeight] = createSignal(200)
  let preview!: HTMLDivElement
  onMount(() => {
    const observer = new ResizeObserver(() => setHeight((preview.clientWidth * 9) / 16))
    observer.observe(preview)
    onCleanup(() => observer.disconnect())
  })
  const leave = (everywhere: boolean) => () => {
    signOut(everywhere).catch((error: unknown) => toast(messageOf(error)))
  }
  return (
    <div class="page narrow">
      <h1>{user()?.name}</h1>
      <section class="card" aria-label="Appearance">
        <Segments legend="Appearance" name="theme" options={THEMES} value={preferences.theme} onChange={(theme) => changePreferences((draft) => ({ ...draft, theme }))} />
      </section>
      <section class="card" aria-labelledby="subtitles">
        <h2 id="subtitles">Subtitles</h2>
        <div class="subtitle-preview" ref={preview}>
          <SubtitleStage cues={SAMPLE} height={height()} place="preview" />
        </div>
        <SubtitleControls name="you" />
      </section>
      <section class="card" aria-labelledby="signing-out">
        <h2 id="signing-out">Signing out</h2>
        <p class="dim">Anything playing stops at once.</p>
        <div class="buttons">
          <button class="button" type="button" onClick={leave(false)}>Sign out here</button>
          <button class="button" type="button" onClick={leave(true)}>Sign out everywhere</button>
        </div>
      </section>
      <p class="dim"><a class="link" href="/third-party-notices.txt" target="_blank" rel="noopener">Open-source licences</a></p>
    </div>
  )
}
