import type { Cue, Theme } from '@strimi/core'
import { createSignal, onCleanup, onMount, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { call } from '../api.ts'
import type { User } from '../api.ts'
import { land } from '../router.ts'
import { capabilities, changePreferences, forget, messageOf, preferences, setUser, user } from '../store.ts'
import { alertsAreBlocked, alertsAreOn, canGetAlerts, needsHomeScreen, turnOffAlerts, turnOnAlerts } from '../ui/alerts.ts'
import { attempt } from '../ui/data.ts'
import { Dialog } from '../ui/dialog.tsx'
import type { DialogHandle } from '../ui/dialog.tsx'
import SavePasskey from '../ui/save-passkey.tsx'
import { Segments } from '../ui/parts.tsx'
import { SubtitleControls, SubtitleStage } from '../ui/subtitles.tsx'
import { toast } from '../ui/toasts.tsx'

const THEMES = [['dark', 'Dark'], ['light', 'Light'], ['system', 'Match device']] as const satisfies [Theme, string][]
const MODES = [['mine', 'Mine'], ['off', 'Off']] as const satisfies [User['alertMode'], string][]
const SAMPLE: Cue[] = [
  { startMs: 0, endMs: 1, lines: [[{ text: 'The harbour is quiet tonight.', italic: false, bold: false }]] },
]

export default function Settings(): JSX.Element {
  const [height, setHeight] = createSignal(200)
  let preview!: HTMLDivElement
  let sure!: DialogHandle
  onMount(() => {
    let frame = 0
    const observer = new ResizeObserver(() => {
      if (!frame) frame = requestAnimationFrame(() => ((frame = 0), setHeight((preview.clientWidth * 9) / 16)))
    })
    observer.observe(preview)
    onCleanup(() => (cancelAnimationFrame(frame), observer.disconnect()))
  })
  const leave = async (everywhere: boolean): Promise<void> => {
    await turnOffAlerts().catch(() => undefined)
    const left = await attempt(async () => (await call(everywhere ? 'POST' : 'DELETE', everywhere ? '/session/everywhere' : '/session'), true))
    if (!left) return
    // Whoever is next starts at the front.
    land('/app')
    forget()
  }
  return (
    <>
      <Segments legend="Appearance" name="theme" options={THEMES} value={preferences().theme} onChange={(theme) => changePreferences((draft) => ({ ...draft, theme }))} />
      <label class="switch">
        <span>Play next episode automatically<small>Start the next episode when credits roll.</small></span>
        <input type="checkbox" checked={preferences().autoPlayNext} onChange={(event) => {
          const autoPlayNext = event.currentTarget.checked
          changePreferences((draft) => ({ ...draft, autoPlayNext }))
        }} />
      </label>
      <Show when={capabilities()?.push.available}><Alerts /></Show>
      <section class="section" aria-label="Subtitles">
        <h2>Subtitles</h2>
        <div class="subtitle-preview" ref={preview}>
          <SubtitleStage cues={SAMPLE} height={height()} place="preview" />
        </div>
        <SubtitleControls name="you" />
      </section>
      <SavePasskey />
      <section class="section" aria-label="Signing out">
        <div class="buttons">
          <button class="button" type="button" onClick={() => void leave(false)}>Sign out here</button>
          <button class="button danger" type="button" onClick={() => sure.open()}>Sign out everywhere</button>
        </div>
        <a class="link small dim" href="/third-party-notices.txt" target="_blank" rel="noopener">Open-source licences</a>
        <Show when={capabilities()?.catalog.available}><p class="small dim">This product uses the TMDB API but is not endorsed or certified by TMDB.</p></Show>
      </section>
      <Dialog label="Sign out everywhere?" ref={(handle) => (sure = handle)}>
        <p>Every phone, computer and TV you use Strimi on is signed out, and anything playing stops.</p>
        <div class="buttons">
          <button class="button danger" type="button" onClick={() => void leave(true)}>Sign out everywhere</button>
          <button class="button" type="button" onClick={() => sure.close()}>Stay signed in</button>
        </div>
      </Dialog>
    </>
  )
}

function Alerts(): JSX.Element {
  const [here, setHere] = createSignal(false)
  const [busy, setBusy] = createSignal(false)
  const [blocked, setBlocked] = createSignal(false)
  onMount(() => void alertsAreOn().then(setHere, () => undefined))
  const mode = () => user()?.alertMode === 'off' ? 'off' : 'mine'
  const choose = async (next: User['alertMode']): Promise<void> => {
    const me = user()
    if (!me) return
    const before = me.alertMode
    setUser({ ...me, alertMode: next })
    const saved = await attempt(async () => (await call('PATCH', '/me/alerts', { mode: next }), true))
    if (!saved && user()?.id === me.id && mode() === next) setUser({ ...me, alertMode: before })
  }
  const flip = async (box: HTMLInputElement): Promise<void> => {
    setBusy(true)
    try {
      await (box.checked ? turnOnAlerts() : turnOffAlerts())
    } catch (error) {
      setBlocked(alertsAreBlocked())
      if (!blocked()) toast(messageOf(error))
    }
    setHere(await alertsAreOn())
    box.checked = here()
    setBusy(false)
  }
  const test = async (): Promise<void> => {
    const answer = await attempt(() => call<{ sent: number }>('POST', '/push/test', {}))
    if (answer) toast(answer.sent > 0 ? 'A test alert is on its way' : 'No device of yours could be reached')
  }
  return (
    <section class="section" aria-label="Alerts">
      <Segments legend="Alerts for titles you asked for" name="alerts" options={MODES} value={mode()} onChange={(next) => void choose(next)} />
      <Show when={mode() !== 'off'}>
        <Show when={canGetAlerts() && !needsHomeScreen()} fallback={<p class="small dim">{needsHomeScreen() ? 'To get alerts on this device, add Strimi to your Home Screen and open it from there.' : 'This browser cannot show alerts.'}</p>}>
          <label class="switch"><span>Alerts on this device</span><input type="checkbox" checked={here()} disabled={busy()} onChange={(event) => void flip(event.currentTarget)} /></label>
          <Show when={blocked() && !here()}><p class="small dim" role="status">Alerts are blocked in your browser settings.</p></Show>
          <Show when={here()}><div class="buttons"><button class="button" type="button" onClick={test}>Send a test alert</button></div></Show>
        </Show>
      </Show>
    </section>
  )
}
