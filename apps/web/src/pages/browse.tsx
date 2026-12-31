import { createEffect, createMemo, createSignal, For, on, onCleanup, onMount, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { call } from '../api.ts'
import { query, setSearch } from '../router.ts'
import { capabilities, kept, messageOf } from '../store.ts'
import { ScoreNotice } from '../ui/score-notice.tsx'
import { Failed, Tabs, TitleCard, Waiting } from '../ui/cards.tsx'
import { onInvalidate, useApi } from '../ui/data.ts'
import type { Card, Kind } from '../ui/shapes.ts'
import { ShelfGrid } from '../ui/shelf-grid.tsx'
import '../styles/forms.css'
import '../styles/browse.css'

type Shelf = 'trending' | Kind
const SHELVES = [['trending', 'Trending'], ['movie', 'Movies'], ['tv', 'TV']] as const satisfies (readonly [Shelf, string])[]
const PAUSE_MS = 220
export default function Browse(): JSX.Element {
  const [text, setText] = createSignal((kept.get('search') as string | undefined) ?? '')
  const filters = () => query() || (kept.get('filters') as string | undefined) || ''
  const setFilters = (search: string): void => {
    kept.set('filters', search)
    setSearch(search && `?${search}`)
  }
  createEffect(() => {
    kept.set('search', text())
    if (query()) kept.set('filters', query())
  })
  const hasCatalog = () => capabilities()?.catalog.available === true
  const [asked, setAsked] = createSignal(text().trim())
  createEffect(on(text, (typed) => {
    const timer = setTimeout(() => setAsked(typed.trim()), typed.trim() === '' ? 0 : PAUSE_MS)
    onCleanup(() => clearTimeout(timer))
  }))
  return (
    <div class="page browse">
      <h1 class="visually-hidden">Browse</h1>
      <input
        class="input search" type="search" enterkeyhint="search" autocomplete="off" autocorrect="off" autocapitalize="off" spellcheck={false} maxlength="100"
        aria-label="Search films and shows" placeholder="Search films and shows" value={text()}
        onInput={(event) => setText(event.currentTarget.value)} onKeyDown={(event) => event.key === 'Enter' && event.currentTarget.blur()}
      />
      <Show when={asked() !== ''} fallback={hasCatalog() ? <Shelves filters={filters()} change={setFilters} /> : <ShelfGrid />}>
        <Found words={asked()} />
      </Show>
    </div>
  )
}

function Found(props: { words: string }): JSX.Element {
  const found = useApi<{ items: Card[]; degraded: boolean; ratingsUnavailable: boolean }>(() => `/catalog/search?q=${encodeURIComponent(props.words)}`)
  // The last answer stays up while the next one is on its way.
  const items = createMemo<Card[] | undefined>((before) => found.value?.items ?? (found.error ? undefined : before))
  return (
    <Show when={items()} fallback={found.error ? <Failed text={found.error} retry={found.refresh} /> : <Waiting shape="grid" />}>
      {(list) => (
        <>
          <Show when={found.value?.degraded}>
            <div class="empty">
              <p class="dim" role="status">Catalog search is temporarily unavailable. Try again in a moment.</p>
              <button class="button" type="button" onClick={() => found.refresh()}>Try again</button>
            </div>
          </Show>
          <Show when={found.value?.ratingsUnavailable}><ScoreNotice retry={found.refresh} /></Show>
          <Show when={list().length > 0} fallback={!found.value?.degraded && <p class="dim">Nothing is called “{props.words}”.</p>}>
            <div class="grid"><For each={list()}>{(card) => <TitleCard card={card} />}</For></div>
          </Show>
        </>
      )}
    </Show>
  )
}

interface Page {
  ratingsUnavailable: boolean
  items: Card[]
  nextPage: number | null
  degraded: boolean
}

function Shelves(props: { filters: string; change: (search: string) => void }): JSX.Element {
  const chosen = createMemo(() => new URLSearchParams(props.filters))
  const shelf = (): Shelf => SHELVES.find(([name]) => name === chosen().get('type'))?.[0] ?? 'trending'
  const change = (next: Record<string, string>): void => {
    const search = new URLSearchParams(Object.entries(next).filter(([, value]) => value !== '')).toString()
    props.change(search)
  }
  const now = () => ({ type: shelf(), genre: chosen().get('genre') ?? '', good: chosen().get('good') ?? '' })
  const genres = useApi<{ genres: { id: number; name: string }[] }>(() => (shelf() === 'trending' ? undefined : `/catalog/genres?type=${shelf()}`))
  const path = () => {
    const { type, genre, good } = now()
    return `/catalog/browse?type=${type}${genre && type !== 'trending' ? `&genre=${genre}` : ''}${good ? '&minScore=70' : ''}`
  }
  return (
    <>
      <div class="filters">
        <Tabs label="What to browse" tabs={SHELVES} value={shelf()} onChange={(type) => change({ type: type === 'trending' ? '' : type, good: now().good })} />
        <div class="chips">
          <Show when={shelf() !== 'trending' && genres.value}>
            {(value) => (
              <span class="chip" data-on={now().genre !== ''}>
                <select aria-label="Genre" value={now().genre} onChange={(event) => change({ ...now(), genre: event.currentTarget.value })}>
                  <option value="">All genres</option>
                  <For each={value().genres}>{(genre) => <option value={genre.id} selected={now().genre === String(genre.id)}>{genre.name}</option>}</For>
                </select>
              </span>
            )}
          </Show>
          <Show when={capabilities()?.ratings.available}>
            <label class="chip"><input type="checkbox" aria-label="70+ only" checked={now().good !== ''} onChange={(event) => change({ ...now(), good: event.currentTarget.checked ? '1' : '' })} />Scored 70+</label>
          </Show>
        </div>
      </div>
      <Show when={path()} keyed>{(at) => <Pages at={at} />}</Show>
    </>
  )
}

/** One shelf, longer each time somebody gets to its end. */
function Pages(props: { at: string }): JSX.Element {
  const key = `pages ${props.at}`
  let controller = new AbortController()
  onCleanup(() => controller.abort())
  type ShelfPage = Page & { missing: number[] }
  const before = kept.get(key) as ShelfPage | undefined
  const [page, setPage] = createSignal<ShelfPage | undefined>(before)
  const [error, setError] = createSignal<string>()
  const [busy, setBusy] = createSignal(false)
  const more = (): Promise<void> => load(false)
  const retryScores = (): Promise<void> => load(true)
  const load = async (retry: boolean): Promise<void> => {
    const current = page()
    if (busy() || (!retry && current && !current.nextPage)) return
    const { signal } = controller
    setBusy(true)
    setError(undefined)
    try {
      // Unfiltered shelves can keep paging during an outage. Revisit only
      // affected pages, keeping their original order and the pagination cursor.
      const missing = new Set(current?.missing)
      const id = (card: Card) => `${card.mediaType}${card.tmdbId}`
      const cards = new Map(current?.items.map((card) => [id(card), card]))
      for (const next of retry ? [...missing] : [current?.nextPage ?? 1]) {
        const answer = await call<Page>('GET', `${props.at}&page=${next}`, undefined, false, signal)
        if (signal.aborted) return
        if (answer.ratingsUnavailable && !answer.degraded) missing.add(next)
        else missing.delete(next)
        for (const card of answer.items) {
          if (!retry || cards.has(id(card))) cards.set(id(card), card)
        }
        const joined = { ...answer, nextPage: retry && current ? current.nextPage : answer.nextPage, missing: [...missing], items: [...cards.values()] }
        kept.set(key, joined)
        setPage(joined)
      }
    } catch (reason) {
      if (!signal.aborted) setError(messageOf(reason))
    } finally {
      if (!signal.aborted) setBusy(false)
    }
  }
  onInvalidate(key, () => {
    controller.abort()
    controller = new AbortController()
    setBusy(false)
    setPage(undefined)
    void more()
  })
  if (!before) void more()
  return (
    <>
      <Show when={page()?.missing.length && !error()}>
        <ScoreNotice retry={retryScores} busy={busy()} />
      </Show>
      <Show when={page()} fallback={<Show when={!error()}><Waiting shape="grid" count={12} /></Show>}>
        {(value) => (
          <Show when={value().items.length > 0} fallback={!value().nextPage && !value().degraded && <p class="dim">Nothing fits that.</p>}>
            <div class="grid"><For each={value().items}>{(card) => <TitleCard card={card} />}</For></div>
          </Show>
        )}
      </Show>
      <Show when={error()}>{(words) => <Failed text={words()} retry={page()?.missing.length ? retryScores : more} />}</Show>
      <Show when={page()?.nextPage && !error()}>
        <Show when={page()?.degraded} fallback={<End seen={more} busy={busy()} />}>
          <Show when={page()?.ratingsUnavailable} fallback={<Failed text="Could not load more titles from the catalog." retry={more} />}>
            <ScoreNotice retry={more} busy={busy()} />
          </Show>
        </Show>
      </Show>
    </>
  )
}

function End(props: { seen: () => Promise<void>; busy: boolean }): JSX.Element {
  let button!: HTMLButtonElement
  onMount(() => {
    const root = button.closest('.app-scroll')
    // Observe once. If a sparse page leaves the button in view, only a tap
    // or scrolling back into the margin can request another batch.
    const observer = new IntersectionObserver(([entry]) => {
      if (entry?.isIntersecting) void props.seen()
    }, { root, rootMargin: '600px' })
    observer.observe(button)
    onCleanup(() => observer.disconnect())
  })
  return <button class="button more" type="button" ref={button} disabled={props.busy} onClick={() => void props.seen()}>Show more</button>
}
