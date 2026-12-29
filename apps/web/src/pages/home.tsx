import { swipe, turn } from '@strimi/core/choosing'
import { availability } from '@strimi/core/wording'
import { createEffect, createSignal, For, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { call } from '../api.ts'
import { go, watch, watching } from '../router.ts'
import { capabilities } from '../store.ts'
import { Art, blocked, Empty, Failed, GoingCard, Rail, routeOf, Score, TitleCard, Waiting } from '../ui/cards.tsx'
import { attempt, refreshTitles, every, useApi } from '../ui/data.ts'
import type { Answer } from '../ui/data.ts'
import { Dialog } from '../ui/dialog.tsx'
import type { DialogHandle } from '../ui/dialog.tsx'
import { EntryEditor, Stars, takeOut } from '../ui/diary-entry.tsx'
import type { EditorHandle } from '../ui/diary-entry.tsx'
import { Close, Play } from '../ui/icons.tsx'
import { play } from '../ui/play.ts'
import type { Diary, Entry, Going, HeroCard, HomeAnswer } from '../ui/shapes.ts'
import { toast } from '../ui/toasts.tsx'
import '../styles/home.css'

export default function Home(): JSX.Element {
  let editor!: EditorHandle
  const home = useApi<HomeAnswer>(() => '/home')
  const diary = useApi<Diary>(() => '/diary')
  every(60_000, home.refresh)
  const films = () => home.value?.recentlyAdded.filter((card) => card.mediaType !== 'tv') ?? []
  const shows = () => home.value?.recentlyAdded.filter((card) => card.mediaType === 'tv') ?? []
  const isEmpty = () => home.value && !home.value.recentlyAdded.length && !home.value.continueWatching.length && !home.value.nextUp.length
  return (
    <div class="home" classList={{ 'on-art': Boolean(home.value?.hero.length) }}>
      <Show when={home.value?.hero.length ? home.value : undefined}>{(value) => <Hero cards={value().hero} going={[...value().continueWatching, ...value().nextUp]} />}</Show>
      <div class="page" classList={{ 'under-hero': Boolean(home.value?.hero.length) }}>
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

/** What is new, starting with what this person asked for. It moves on by itself until somebody looks closer. */
function Hero(props: { cards: HeroCard[]; going: Going[] }): JSX.Element {
  const [at, setAt] = createSignal(0)
  const [seen, setSeen] = createSignal(new Set([0]))
  const still = matchMedia('(prefers-reduced-motion: reduce)').matches
  const current = () => at() < props.cards.length ? at() : 0
  const card = () => props.cards[current()] as HeroCard
  const thumbnail = (address: string): string => {
    const url = new URL(address, location.origin)
    url.searchParams.set('w', '320')
    return url.pathname + url.search
  }
  const show = (next: number): void => {
    setSeen((before) => new Set([...before, next, turn(next, 1, props.cards.length)]))
    setAt(next)
  }
  // The next picture is fetched while this one is up, so it never fades to grey.
  createEffect(() => void (props.cards.length > 1 && setTimeout(() => setSeen((before) => new Set([...before, 1])), 1_500)))
  const begun = () => props.going.find((one) => (card().mediaType === 'tv' ? one.seriesId === card().itemId : one.itemId === card().itemId))
  const verb = () => {
    const going = begun()
    return [going?.resumeMs ? 'Resume' : 'Watch', going?.label].filter(Boolean).join(' ')
  }
  const start = (): void => {
    const going = begun()
    if (blocked(going)) return go(routeOf(card()))
    if (going?.itemId) watch(going.itemId, card().title, going.tmdbId ? { mediaType: going.mediaType, tmdbId: going.tmdbId } : undefined)
    else void play(card())
  }
  const facts = () => [
    card().year,
    card().partial && availability({ inLibrary: true, readyEpisodes: card().readyEpisodes ?? 0, partial: true }),
    card().addedBy ? `Added by ${card().addedBy}` : card().addedByYou && 'You asked for this',
  ].filter(Boolean)
  let from: { x: number; y: number } | undefined
  return (
    <section
      class="hero dark-room" aria-label="New here" data-paused={watching() !== undefined}
      onPointerDown={(event) => (from = { x: event.clientX, y: event.clientY })}
      onPointerUp={(event) => {
        const way = from ? swipe(event.clientX - from.x, event.clientY - from.y) : 0
        from = undefined
        if (way !== 0 && event.pointerType !== 'mouse') show(turn(current(), way, props.cards.length))
      }}
    >
      <div class="hero-pictures" aria-hidden="true">
        <For each={props.cards}>
          {(one, index) => (
            <div class="hero-picture" data-on={index() === current()}>
              <Show when={seen().has(index())}><Art src={one.backdropUrl} name={one.title} words={false} eager /></Show>
            </div>
          )}
        </For>
      </div>
      <Show when={card()} keyed>
        {(one) => (
          <div class="hero-words">
            <h1>{one.title}</h1>
            <p class="facts"><Score of={one.ratings} /><For each={facts()}>{(fact) => <span>{fact}</span>}</For></p>
            <Show when={one.overview}>{(text) => <p class="overview">{text()}</p>}</Show>
            <div class="buttons">
              <Show when={!blocked(begun())} fallback={<button class="button primary" type="button" onClick={start}>See episodes</button>}>
                <button class="button primary" type="button" onClick={start}><Play /> {verb()}</button>
                <button class="button" type="button" onClick={() => go(routeOf(one))}>Details</button>
              </Show>
            </div>
          </div>
        )}
      </Show>
      <Show when={props.cards.length > 1}>
        <div class="hero-turns" role="group" aria-label="New titles">
          <For each={props.cards}>
            {(one, index) => (
              <button type="button" aria-label={one.title} aria-current={index() === current()} onClick={() => show(index())}>
                <span class="wide"><Art src={thumbnail(one.backdropUrl)} name={one.title} words={false} /></span>
                <span class="bar"><span classList={{ filling: index() === current() && !still }} onAnimationEnd={() => show(turn(current(), 1, props.cards.length))} /></span>
              </button>
            )}
          </For>
        </div>
      </Show>
    </section>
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
