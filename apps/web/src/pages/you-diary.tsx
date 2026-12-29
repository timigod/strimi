import { dayWords } from '@strimi/core/wording'
import { createMemo, createSignal, For, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { call } from '../api.ts'
import { capabilities } from '../store.ts'
import { Art, Empty, Failed, Waiting } from '../ui/cards.tsx'
import { afterWatching, attempt, every, today, useApi } from '../ui/data.ts'
import type { Answer } from '../ui/data.ts'
import { Dialog } from '../ui/dialog.tsx'
import type { DialogHandle } from '../ui/dialog.tsx'
import { EntryEditor, NotSent, Rated } from '../ui/diary-entry.tsx'
import type { EditorHandle, TakenOut } from '../ui/diary-entry.tsx'
import { Again, Heart } from '../ui/icons.tsx'
import type { Diary, Entry } from '../ui/shapes.ts'
import { toast } from '../ui/toasts.tsx'

const FIRST = 40

export default function DiaryView(): JSX.Element {
  const diary = useApi<Diary>(() => '/diary')
  const hasLetterboxd = (): boolean => capabilities()?.diary.providers.includes('letterboxd') === true
  const link = useApi<Status>(() => (hasLetterboxd() ? '/letterboxd/status' : undefined))
  const refresh = async (): Promise<void> => {
    await diary.refresh()
    if (hasLetterboxd()) await link.refresh()
  }
  let editor!: EditorHandle
  const [all, setAll] = createSignal(false)
  const entries = () => diary.value?.entries ?? []
  /** By month, newest first, as pages in a diary are. */
  const months = createMemo(() => {
    const found = new Map<string, Entry[]>()
    for (const entry of all() ? entries() : entries().slice(0, FIRST)) {
      const month = entry.watchedDate.slice(0, 7)
      found.set(month, [...(found.get(month) ?? []), entry])
    }
    return [...found]
  })
  const monthName = (month: string): string => dayWords(`${month}-01`, '0001-01-01').slice(2)
  afterWatching(refresh)
  // While the server is still sending a film to Letterboxd, keep checking until it settles.
  every(1_000, refresh, () => hasLetterboxd() && entries().some((entry) => entry.remoteStatus === 'pending'))
  return (
    <>
      <Show when={diary.value} fallback={diary.error ? <Failed text={diary.error} retry={refresh} /> : <Waiting shape="rows" count={5} />}>
        <Show when={entries().length > 0} fallback={<Empty text="Films you finish here go into your diary by themselves." />}>
          <For each={months()}>
            {([month, inMonth]) => (
              <section class="diary-month" aria-label={monthName(month)}>
                <h2>{monthName(month)}</h2>
                <ol>
                  <For each={inMonth}>{(entry) => <li><Line entry={entry} open={() => editor.open(entry)} /><NotSent entry={entry} onAnswer={refresh} /></li>}</For>
                </ol>
              </section>
            )}
          </For>
          <Show when={!all() && entries().length > FIRST}><button class="button" type="button" onClick={() => setAll(true)}>Show all {entries().length}</button></Show>
        </Show>
      </Show>
      <Show when={hasLetterboxd()}>
        <Show when={diary.value?.leftBehind.length}><StillThere entries={diary.value?.leftBehind ?? []} refresh={refresh} /></Show>
        <Letterboxd link={link} refresh={refresh} />
      </Show>
      <Files hasAny={entries().length > 0} refresh={refresh} />
      <EntryEditor ref={(handle) => (editor = handle)} onSaved={() => void refresh()} />
    </>
  )
}

function Line(props: { entry: Entry; open: () => void }): JSX.Element {
  return (
    <button class="diary-line" type="button" aria-label={`${props.entry.title}, ${dayWords(props.entry.watchedDate, today())}`} onClick={() => props.open()}>
      <span class="day">{Number(props.entry.watchedDate.slice(8, 10))}</span>
      <span class="poster"><Art src={props.entry.poster} name={props.entry.title} words={false} /></span>
      <span class="what">
        <b>{props.entry.title} <span class="dim">{props.entry.year}</span></b>
        <span class="marks">
          <Show when={props.entry.rating}>{(rating) => <Rated value={rating()} />}</Show>
          <Show when={props.entry.liked}><span class="liked" role="img" aria-label="Liked"><Heart /></span></Show>
          <Show when={props.entry.rewatch}><span role="img" aria-label="Seen before"><Again /></span></Show>
        </span>
        <Show when={props.entry.reviewText}>{(text) => <span class="said">{text()}</span>}</Show>
      </span>
    </button>
  )
}

/** Films taken out here that are in the other diary still. */
function StillThere(props: { entries: Entry[]; refresh: () => Promise<void> }): JSX.Element {
  const [busy, setBusy] = createSignal(false)
  const again = async ({ id, title }: Entry): Promise<void> => {
    setBusy(true)
    const answer = await attempt(() => call<TakenOut>('POST', '/letterboxd/undo', { entryId: id }))
    await props.refresh()
    setBusy(false)
    if (answer) toast(answer.ok ? `${title} is off Letterboxd` : String(answer.message))
  }
  return (
    <section class="section" aria-label="Still on Letterboxd">
      <h2>Still on Letterboxd</h2>
      <div class="lines">
        <For each={props.entries}>
          {(entry) => (
            <div class="line">
              <span class="what"><b>{entry.title}</b><span>{entry.remoteError}</span></span>
              <button class="button" type="button" disabled={busy()} aria-label={`Take ${entry.title} off Letterboxd`} onClick={() => void again(entry)}>Try again</button>
            </div>
          )}
        </For>
      </div>
    </section>
  )
}

interface Status {
  status: 'connected' | 'disconnected' | 'expired' | 'reconnect'
  username: string | null
  displayName?: string | null
  autoLog: boolean
}

function Letterboxd(props: { link: Answer<Status>; refresh: () => Promise<void> }): JSX.Element {
  let dialog!: DialogHandle
  let username!: HTMLInputElement
  let password!: HTMLInputElement
  const [busy, setBusy] = createSignal(false)
  const act = async (run: () => Promise<unknown>, said?: string): Promise<boolean> => {
    setBusy(true)
    const done = await attempt(async () => (await run(), true))
    await props.link.refresh()
    setBusy(false)
    if (done && said) toast(said)
    return done === true
  }
  const connect = async (event: SubmitEvent): Promise<void> => {
    event.preventDefault()
    const done = await act(() => call('POST', '/letterboxd/connect', { username: username.value.trim(), password: password.value }), 'Letterboxd is connected')
    password.value = ''
    if (!done) return
    dialog.close()
    await props.refresh()
  }
  const isOn = () => props.link.value?.status === 'connected'
  const signedOut = () => props.link.value?.status === 'expired' || props.link.value?.status === 'reconnect'
  return (
    <Show when={props.link.value}>
      {(status) => (
        <section class="panel-box" aria-label="Letterboxd">
          <div class="line">
            <span class="what">
              <h2>Letterboxd</h2>
              <span>{isOn() ? `Connected as ${status().username}` : signedOut() ? 'Letterboxd signed you out. Connect again.' : 'Send what you watch to your Letterboxd diary.'}</span>
            </span>
            <Show when={isOn()} fallback={<button class="button primary" type="button" onClick={() => dialog.open()}>Connect</button>}>
              <button class="button" type="button" disabled={busy()} onClick={() => void act(() => call('POST', '/letterboxd/disconnect', {}), 'Letterboxd is disconnected')}>Disconnect</button>
            </Show>
          </div>
          <Show when={isOn()}>
            <label class="switch">
              <span>Send films when I finish them</span>
              <input type="checkbox" checked={status().autoLog} disabled={busy()} onChange={(event) => void act(() => call('PATCH', '/letterboxd/settings', { autoLog: event.currentTarget.checked }))} />
            </label>
          </Show>
          <Dialog label="Connect Letterboxd" ref={(handle) => (dialog = handle)}>
            <form class="form" onSubmit={connect}>
              <label class="field"><span>Letterboxd username</span><input class="input" ref={username} name="username" required autocomplete="off" autocapitalize="none" spellcheck={false} value={status().username ?? ''} /></label>
              <label class="field"><span>Password</span><input class="input" ref={password} name="password" type="password" required autocomplete="off" /></label>
              <button class="button primary" type="submit" disabled={busy()}>Connect</button>
            </form>
          </Dialog>
        </section>
      )}
    </Show>
  )
}

interface Imported {
  imported: number
  alreadyThere: number
  notFound: { row: number; name: string; year: string | null }[]
  unreadableRows: number[]
  left: number
}

function Files(props: { hasAny: boolean; refresh: () => Promise<void> }): JSX.Element {
  let result!: DialogHandle
  const [busy, setBusy] = createSignal(false)
  const [came, setCame] = createSignal<Imported>()
  const bring = async (input: HTMLInputElement): Promise<void> => {
    const file = input.files?.[0]
    if (!file) return
    setBusy(true)
    const answer = await attempt(async () => call<Imported>('POST', '/diary/import.csv', await file.text()))
    setBusy(false)
    input.value = ''
    if (!answer) return
    setCame(answer)
    result.open()
    await props.refresh()
  }
  const films = (count: number): string => `${count} film${count === 1 ? '' : 's'}`
  return (
    <section class="section" aria-label="Your diary as a file">
      <h2>Your diary as a file</h2>
      <div class="buttons">
        <label class="button file" data-busy={busy()}>
          {busy() ? 'Bringing them in' : 'Bring in a CSV'}
          <input type="file" accept=".csv,text/csv" aria-label="Bring in a CSV" disabled={busy()} onChange={(event) => void bring(event.currentTarget)} />
        </label>
        <Show when={props.hasAny}><a class="button" href="/api/diary/export.csv" download="strimi-diary.csv">Save as CSV</a></Show>
      </div>
      <p class="small dim">A file from Letterboxd works too.</p>
      <Dialog label={came()?.imported ? `${films(came()?.imported ?? 0)} came in` : 'Nothing new came in'} ref={(handle) => (result = handle)}>
        <Show when={came()?.alreadyThere}>{(count) => <p>{films(count())} {count() === 1 ? 'was' : 'were'} there already.</p>}</Show>
        <Show when={came()?.left}>{(count) => <p>{films(count())} did not fit this time. Bring the same file in again for the rest.</p>}</Show>
        <Show when={came()?.notFound.length}>
          <div class="section"><p>These were not found:</p><ul class="not-found"><For each={came()?.notFound}>{(one) => <li>{one.name} <span class="dim">{one.year}</span></li>}</For></ul></div>
        </Show>
        <Show when={came()?.unreadableRows.length}>{(count) => <p>{count()} row{count() === 1 ? '' : 's'} could not be read.</p>}</Show>
        <div class="buttons"><button class="button primary" type="button" onClick={() => result.close()}>Done</button></div>
      </Dialog>
    </section>
  )
}
