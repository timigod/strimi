import { createSignal, For, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { call } from '../api.ts'
import { capabilities } from '../store.ts'
import { attempt, today } from './data.ts'
import { Dialog } from './dialog.tsx'
import type { DialogHandle } from './dialog.tsx'
import { Heart, Star } from './icons.tsx'
import type { Entry } from './shapes.ts'
import { toast } from './toasts.tsx'
import '../styles/forms.css'
import '../styles/diary.css'

/** Half a star at a time: the left or the right half of each. */
export function Stars(props: { value: number | null; onChange: (value: number | null) => void }): JSX.Element {
  const step = (by: number): void => props.onChange(Math.min(5, Math.max(0.5, (props.value ?? 0) + by)))
  const press = (event: PointerEvent & { currentTarget: HTMLElement }): void => {
    const { left, width } = event.currentTarget.getBoundingClientRect()
    const value = Math.min(5, Math.max(0.5, Math.ceil(((event.clientX - left) / width) * 10) / 2))
    props.onChange(value === props.value ? null : value)
  }
  const key = (event: KeyboardEvent): void => {
    const by = { ArrowRight: 0.5, ArrowUp: 0.5, ArrowLeft: -0.5, ArrowDown: -0.5 }[event.key]
    if (!by) return
    event.preventDefault()
    step(by)
  }
  return (
    <div
      class="stars" role="slider" tabindex="0" aria-label="Rating" aria-valuemin="0" aria-valuemax="5" aria-valuenow={props.value ?? 0}
      aria-valuetext={props.value ? `${props.value} of 5 stars` : 'No rating'} style={{ '--filled': `${(props.value ?? 0) * 20}%` }} onPointerUp={press} onKeyDown={key}
    >
      <FiveStars />
      <div class="filled"><FiveStars /></div>
    </div>
  )
}

/** The same stars, only to read. */
export const Rated = (props: { value: number }): JSX.Element => (
  <span class="rated" role="img" aria-label={`${props.value} of 5 stars`} style={{ '--filled': `${props.value * 20}%` }}>
    <FiveStars />
    <span class="filled"><FiveStars /></span>
  </span>
)

const FiveStars = (): JSX.Element => <For each={[1, 2, 3, 4, 5]}>{() => <Star />}</For>

/** What is needed to write a film down that nobody has watched here. */
export interface NewEntry {
  tmdbId: number
  title: string
  year?: string | null
  poster?: string | null
}

export interface EditorHandle {
  open: (what: Entry | NewEntry) => void
}

export interface TakenOut {
  ok: boolean
  /** Why the copy in the other diary is still there. */
  message?: string
}

/** Takes an entry out, and says so when its copy in the other diary would not go. */
export async function takeOut(entry: Entry, refresh: () => unknown): Promise<void> {
  // The entry may be another one as soon as the diary is fetched again.
  const { id } = entry
  // Only the server knows whether there is a copy by now. Without one it answers at once.
  const both = capabilities()?.diary.providers.includes('letterboxd')
  const answer = await attempt(() => (both ? call<TakenOut>('POST', '/letterboxd/undo', { entryId: id }) : call<TakenOut>('POST', `/diary/${id}/undo`, {})))
  if (!answer) return
  await refresh()
  toast(answer.ok ? 'Taken out of your diary' : `Taken out here. ${answer.message}`, { label: 'Undo', run: () => void attempt(() => call('POST', `/diary/${id}/restore`, {})).then(refresh) })
}

/** Why a film is not in the other diary, and a way to send it once more. */
export function NotSent(props: { entry: Entry; onAnswer: (entry: Entry) => unknown }): JSX.Element {
  const [busy, setBusy] = createSignal(false)
  const again = async (): Promise<void> => {
    const { id, title } = props.entry
    setBusy(true)
    const answer = await attempt(() => call<{ entry: Entry }>('POST', '/diary/sync/sync', { entryId: id }))
    if (answer) await props.onAnswer(answer.entry)
    setBusy(false)
    if (!answer) return
    const { remoteStatus, remoteError } = answer.entry
    toast(remoteStatus === 'synced' ? `${title} is on Letterboxd` : remoteError ?? 'Letterboxd could not be reached. Strimi will try again.')
  }
  return (
    <Show when={props.entry.remoteStatus === 'failed'}>
      <div class="not-sent">
        <span class="error">{props.entry.remoteError ?? 'This film is not on Letterboxd.'}</span>
        <Show when={capabilities()?.diary.providers.includes('letterboxd')}>
          <button class="button" type="button" disabled={busy()} aria-label={`Try again to send ${props.entry.title} to Letterboxd`} onClick={() => void again()}>Try again</button>
        </Show>
      </div>
    </Show>
  )
}

const isEntry = (what: Entry | NewEntry): what is Entry => 'id' in what

export function EntryEditor(props: { ref: (handle: EditorHandle) => void; onSaved: () => void }): JSX.Element {
  let dialog!: DialogHandle
  const [what, setWhat] = createSignal<Entry | NewEntry>()
  // A copy, since the diary can change underneath while somebody writes.
  props.ref({ open: (next) => (setWhat({ ...next }), dialog.open()) })
  return (
    <Dialog label={what()?.title ?? 'Diary'} ref={(handle) => (dialog = handle)} onClose={() => setWhat(undefined)}>
      <Show when={what()} keyed>
        {(chosen) => <Form what={chosen} changed={props.onSaved} done={() => (dialog.close(), props.onSaved())} />}
      </Show>
    </Dialog>
  )
}

function Form(props: { what: Entry | NewEntry; changed: () => void; done: () => void }): JSX.Element {
  const entry = isEntry(props.what) ? props.what : undefined
  const [sent, setSent] = createSignal(entry)
  const [rating, setRating] = createSignal(entry?.rating ?? null)
  const [liked, setLiked] = createSignal(entry?.liked ?? false)
  const [text, setText] = createSignal(entry?.reviewText ?? '')
  const [busy, setBusy] = createSignal(false)
  let date!: HTMLInputElement
  let rewatch!: HTMLInputElement
  const [spoilers, setSpoilers] = createSignal(entry?.containsSpoilers ?? false)
  const [shown, setShown] = createSignal(entry?.publishReview ?? false)

  const save = async (event: SubmitEvent): Promise<void> => {
    event.preventDefault()
    const written = text().trim()
    const body = {
      watchedDate: date.value, rating: rating(), liked: liked(), reviewText: written,
      containsSpoilers: written !== '' && spoilers(), publishReview: written !== '' && capabilities()?.mode !== 'solo' && shown(),
      ...(entry || rewatch.checked ? { rewatch: rewatch.checked } : {}),
    }
    setBusy(true)
    const { tmdbId, title, year, poster } = props.what
    const saved = await attempt(() => entry
      ? call('PATCH', `/diary/${entry.id}`, { ...body, dismissed: true })
      : call('POST', '/diary', { ...body, tmdbId, title, ...(year && { year }), ...(poster && { poster }) }))
    setBusy(false)
    if (!saved) return
    toast('Saved in your diary')
    props.done()
  }
  const leave = async (gone: Entry): Promise<void> => {
    setBusy(true)
    await takeOut(gone, props.done)
    setBusy(false)
  }
  return (
    <form class="entry-form" onSubmit={save}>
      <div class="entry-rating">
        <Stars value={rating()} onChange={setRating} />
        <button class="heart" type="button" aria-label="Like" aria-pressed={liked()} onClick={() => setLiked(!liked())}><Heart /></button>
      </div>
      <div class="entry-day">
        <label class="field">
          <span>Watched on</span>
          <input class="input" type="date" ref={date} required max={today()} value={entry?.watchedDate ?? today()} />
        </label>
        <label class="chip"><input type="checkbox" ref={rewatch} checked={entry?.rewatch ?? false} />Seen before</label>
      </div>
      <label class="field">
        <span>Review</span>
        <textarea class="input" rows="4" maxlength="5000" value={text()} onInput={(event) => setText(event.currentTarget.value)} />
      </label>
      <Show when={text().trim() !== ''}>
        <div>
          <Show when={capabilities()?.mode !== 'solo'}>
            <label class="switch"><span>Show my review to friends</span><input type="checkbox" checked={shown()} onChange={(event) => setShown(event.currentTarget.checked)} /></label>
          </Show>
          <label class="switch"><span>It gives the story away</span><input type="checkbox" checked={spoilers()} onChange={(event) => setSpoilers(event.currentTarget.checked)} /></label>
        </div>
      </Show>
      <Show when={sent()}>{(now) => <NotSent entry={now()} onAnswer={(next) => (setSent(next), props.changed())} />}</Show>
      <div class="buttons">
        <button class="button primary" type="submit" disabled={busy()}>Save</button>
        <Show when={entry}>{(gone) => <button class="button" type="button" disabled={busy()} onClick={() => void leave(gone())}>{gone().automatic ? 'Not me' : 'Take it out'}</button>}</Show>
      </div>
    </form>
  )
}
