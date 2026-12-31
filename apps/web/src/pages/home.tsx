import { createSignal, For, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { call } from '../api.ts'
import { capabilities } from '../store.ts'
import { ScoreNotice } from '../ui/score-notice.tsx'
import { Art, Empty, Failed, GoingCard, Rail, TitleCard, Waiting } from '../ui/cards.tsx'
import { attempt, refreshTitles, every, useApi } from '../ui/data.ts'
import type { Answer } from '../ui/data.ts'
import { Dialog } from '../ui/dialog.tsx'
import type { DialogHandle } from '../ui/dialog.tsx'
import { EntryEditor, Stars, takeOut } from '../ui/diary-entry.tsx'
import type { EditorHandle } from '../ui/diary-entry.tsx'
import { Close } from '../ui/icons.tsx'
import type { Diary, Entry, HomeAnswer } from '../ui/shapes.ts'
import { toast } from '../ui/toasts.tsx'
import '../styles/home.css'

export default function Home(): JSX.Element {
  let editor!: EditorHandle
  const home = useApi<HomeAnswer>(() => '/home')
  const diary = useApi<Diary>(() => '/diary')
  every(60_000, home.refresh)
  const recent = () => home.value?.recentlyAdded ?? []
  const films = () => recent().filter((card) => card.mediaType !== 'tv')
  const shows = () => recent().filter((card) => card.mediaType === 'tv')
  const isEmpty = () => home.value && !recent().length && !home.value.continueWatching.length && !home.value.nextUp.length
  return (
    <div class="home">
      <div class="page">
        <Show when={!isEmpty()}><h1 class="visually-hidden">Home</h1></Show>
        <Show when={home.error}>{(text) => <Failed text={text()} retry={home.refresh} />}</Show>
        <Show when={!home.value && !home.error}><Waiting shape="rail" /></Show>
        <Show when={isEmpty()}>
          <h1>Nothing here yet</h1>
          <Empty
            browse={capabilities()?.catalog.available === true}
            text={capabilities()?.streaming.available ? 'Films and shows appear here as soon as your library has some.' : 'This Strimi is not connected to a media server yet.'}
          />
        </Show>
        <EntryEditor ref={(handle) => (editor = handle)} onSaved={refreshTitles} />
        <Show when={diary.value?.pendingPrompt} keyed>{(film) => <HowWasIt film={film} editor={editor} />}</Show>
        <KeepWatching home={home} />
        <Show when={home.value?.nextUp.length}>
          <Rail name="Next up" wide><For each={home.value?.nextUp}>{(going) => <GoingCard going={going} />}</For></Rail>
        </Show>
        <Show when={home.value?.ratingsUnavailable}><ScoreNotice retry={home.refresh} /></Show>
        <Show when={recent().length}>
          <Rail name="Recently added">
            <For each={recent()}>{(card, index) => <TitleCard card={card} plain eager={index() < 6} />}</For>
          </Rail>
        </Show>
        <Show when={films().length}>
          <Rail name="New films"><For each={films()}>{(card) => <TitleCard card={card} plain />}</For></Rail>
        </Show>
        <Show when={shows().length}>
          <Rail name="New shows"><For each={shows()}>{(card) => <TitleCard card={card} plain />}</For></Rail>
        </Show>
      </div>
    </div>
  )
}

function HowWasIt(props: { film: Entry; editor: EditorHandle }): JSX.Element {
  const change = async (body: object): Promise<void> => {
    await attempt(() => call('PATCH', `/diary/${props.film.id}`, { ...body, dismissed: true }))
    refreshTitles()
  }
  const rate = (rating: number | null): void => {
    const film = { ...props.film, rating }
    void change({ rating }).then(() => toast(`${film.title}: ${rating} of 5`, { label: 'Say more', run: () => props.editor.open(film) }))
  }
  return (
    <section class="how-was-it" aria-label={`How was ${props.film.title}?`}>
      <div class="poster"><Art src={props.film.poster} name={props.film.title} /></div>
      <h2>How was {props.film.title}?</h2>
      <Stars value={props.film.rating} onChange={rate} />
      <div class="buttons">
        <button class="link" type="button" onClick={() => props.editor.open(props.film)}>Write about it</button>
        <button class="link" type="button" onClick={() => void takeOut(props.film, refreshTitles)}>Not me</button>
      </div>
      <button class="round" type="button" aria-label="Close" onClick={() => void change({})}><Close /></button>
    </section>
  )
}

interface Preview {
  total: number
  removable: number
  activePlaying: number
  snapshot: string
}

function KeepWatching(props: { home: Answer<HomeAnswer> }): JSX.Element {
  let dialog!: DialogHandle
  const [preview, setPreview] = createSignal<Preview>()
  const undo = (operationId: string) => ({
    label: 'Undo',
    run: () => void attempt(() => call('POST', '/me/continue-watching/undo', { operationId })).then(refreshTitles),
  })
  const remove = async (going: HomeAnswer['continueWatching'][number]): Promise<void> => {
    const { itemId, title } = going
    const done = await attempt(() => call<{ operationId: string | null }>('POST', `/me/continue-watching/${itemId}/remove`, {}))
    if (!done) return
    refreshTitles()
    toast(`${title} removed`, done.operationId ? undo(done.operationId) : undefined)
  }
  const ask = async (): Promise<void> => {
    const answer = await attempt(() => call<Preview>('GET', '/me/continue-watching/clear-preview'))
    if (!answer) return
    setPreview(answer)
    dialog.open()
  }
  const clear = async (): Promise<void> => {
    const snapshot = preview()?.snapshot
    dialog.close()
    const done = await attempt(() => call<{ operationId: string | null; cleared: number }>('POST', '/me/continue-watching/clear', { snapshot }))
    refreshTitles()
    if (done?.cleared) toast('Continue watching is clear', done.operationId ? undo(done.operationId) : undefined)
  }
  const count = () => preview()?.removable ?? 0
  return (
    <>
      <Show when={props.home.value?.continueWatching.length}>
        <Rail name="Continue watching" wide extra={<button class="link" type="button" onClick={ask}>Clear all</button>}>
          <For each={props.home.value?.continueWatching}>
            {(going) => (
              <GoingCard going={going} extra={<button class="remove" type="button" aria-label={`Remove ${going.title} from Continue watching`} onClick={() => void remove(going)}><Close /></button>} />
            )}
          </For>
        </Rail>
      </Show>
      <Dialog label="Clear Continue watching?" ref={(handle) => (dialog = handle)}>
        <p>
          {count() === 1 ? 'One title loses' : `${count()} titles lose`} your place in {count() === 1 ? 'it' : 'them'}, here and on your TV.
          {preview()?.activePlaying ? ' What is playing right now stays.' : ''}
        </p>
        <div class="buttons">
          <button class="button primary" type="button" disabled={count() === 0} onClick={clear}>Clear {count()}</button>
          <button class="button" type="button" onClick={() => dialog.close()}>Keep them</button>
        </div>
      </Dialog>
    </>
  )
}
