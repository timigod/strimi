import { dayWords } from '@strimi/core/wording'
import { createMemo, createSignal, For, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { capabilities } from '../store.ts'
import { Failed, Tabs, Waiting } from '../ui/cards.tsx'
import { today, useApi } from '../ui/data.ts'
import { Rated } from '../ui/diary-entry.tsx'
import type { Hub } from '../ui/shapes.ts'

interface Quote {
  score?: number | null
  sentiment?: 'POSITIVE' | 'NEGATIVE' | null
  rating?: string | null
  publication?: string | null
  author?: string | null
  date?: string | null
  quote?: string | null
  spoiler?: boolean
  url?: string | null
  topCritic?: boolean
  verified?: boolean
}
interface Source {
  status: string
  critics?: Quote[]
  audience?: Quote[]
  consensus?: string | null
  url?: string | null
  season?: number | null
  availableSeasons?: number[]
}
interface Said {
  friends: { id: string; reviewer: string; rating: number | null; liked: boolean; reviewText: string | null; containsSpoilers: boolean; watchedDate: string }[]
  tmdb: { id: string; author: string; rating: number | null; reviewText: string; writtenAt: string | null; url: string | null }[]
  critics: { available: boolean; unreleased?: boolean; metacritic?: Source; rottenTomatoes?: Source }
}
type Who = 'critics' | 'friends' | 'community'
const NAMES = { critics: 'Critics', friends: 'Friends', community: 'Community' }

export function Reviews(props: { title: Hub }): JSX.Element {
  const [season, setSeason] = createSignal<number>()
  const [again, setAgain] = createSignal(false)
  const said = useApi<Said>(() => {
    const query = new URLSearchParams()
    const number = season()
    if (number) query.set('season', String(number))
    if (again()) query.set('retry', '1')
    const search = query.toString()
    return `/catalog/${props.title.mediaType}/${props.title.tmdbId}/reviews${search && `?${search}`}`
  })
  const counts = (): Record<Who, number> => {
    const critics = said.value?.critics
    const written = [critics?.metacritic, critics?.rottenTomatoes].map((one) => (one?.critics?.length ?? 0) + (one?.audience?.length ?? 0) + (one?.status === 'unavailable' ? 1 : 0))
    return { critics: critics?.available && !critics.unreleased ? written.reduce((sum, one) => sum + one, 0) : 0, friends: said.value?.friends.length ?? 0, community: said.value?.tmdb.length ?? 0 }
  }
  /** Nobody is offered a list that can never have anything in it. */
  const tabs = createMemo(() => (Object.keys(NAMES) as Who[]).filter((who) => counts()[who] > 0 || (who === 'friends' && capabilities()?.mode === 'friends')))
  const [chosen, setChosen] = createSignal<Who>()
  const open = () => (tabs().includes(chosen() as Who) ? chosen() : tabs()[0]) as Who
  const seasons = () => said.value?.critics.rottenTomatoes?.availableSeasons ?? said.value?.critics.metacritic?.availableSeasons ?? []
  const retry = (): void => void (again() ? said.refresh() : setAgain(true))
  return (
    <Show when={said.value ? tabs().length > 0 : true}>
      <section class="section reviews" aria-label="Reviews">
        <h2>Reviews</h2>
        <Show when={said.value} fallback={said.error ? <Failed text={said.error} retry={said.refresh} /> : <Waiting shape="rows" count={2} />}>
          {(value) => (
            <>
              <Tabs label="Who wrote them" tabs={tabs().map((who) => [who, NAMES[who]] as const)} value={open()} onChange={setChosen} />
              <Show when={open() === 'critics'}>
                <Show when={seasons().length > 1}>
                  <div class="chips" role="group" aria-label="Season">
                    <For each={seasons()}>
                      {(number) => <button class="chip" type="button" aria-pressed={(season() ?? value().critics.rottenTomatoes?.season ?? seasons()[0]) === number} onClick={() => setSeason(number)}>Season {number}</button>}
                    </For>
                  </div>
                </Show>
                <div class="sources">
                  <CriticsAt name="Rotten Tomatoes" source={value().critics.rottenTomatoes} score={props.title.ratings?.rottenTomatoes} percent retry={retry} />
                  <CriticsAt name="Metacritic" source={value().critics.metacritic} score={props.title.ratings?.metacritic} retry={retry} />
                </div>
              </Show>
              <Show when={open() === 'friends'}>
                <div class="quotes">
                  <For each={value().friends} fallback={<p class="dim">No friend has written about this yet.</p>}>
                    {(one) => <Words text={one.reviewText} by={one.reviewer} when={one.watchedDate} stars={one.rating} spoiler={one.containsSpoilers} />}
                  </For>
                </div>
              </Show>
              <Show when={open() === 'community'}>
                <div class="quotes">
                  <For each={value().tmdb}>{(one) => <Words text={one.reviewText} by={one.author} when={one.writtenAt} stars={one.rating} url={one.url} />}</For>
                </div>
              </Show>
            </>
          )}
        </Show>
      </section>
    </Show>
  )
}

function CriticsAt(props: { name: string; source: Source | undefined; score: number | null | undefined; percent?: boolean; retry: () => void }): JSX.Element {
  return (
    <Show when={props.source && props.source.status !== 'empty' ? props.source : undefined}>
      {(source) => (
        <section class="source" aria-label={props.name}>
          <header>
            <h3>{props.name}</h3>
            <Show when={props.score}>{(score) => <b class="big">{score()}{props.percent ? '%' : ''}</b>}</Show>
          </header>
          <Show when={source().status !== 'unavailable'} fallback={<Failed text={`${props.name} did not answer.`} retry={props.retry} />}>
            <Show when={source().consensus}>{(text) => <p class="consensus">{text()}</p>}</Show>
            <Quotes name="Critics" list={source().critics} outOf={100} />
            <Quotes name="Audience" list={source().audience} outOf={props.percent ? 5 : 10} />
          </Show>
        </section>
      )}
    </Show>
  )
}

function Quotes(props: { name: string; list: Quote[] | undefined; outOf: number }): JSX.Element {
  const [all, setAll] = createSignal(false)
  const shown = () => (props.list ?? []).filter((one) => one.quote).slice(0, all() ? undefined : 4)
  return (
    <Show when={shown().length > 0}>
      <div class="quotes">
        <h4>{props.name}</h4>
        <For each={shown()}>
          {(one) => (
            <Words
              text={one.quote} by={[one.author, one.publication].filter(Boolean).join(', ')} when={one.date} url={one.url} spoiler={one.spoiler === true}
              mark={one.rating ?? (typeof one.score === 'number' ? `${one.score} of ${props.outOf}` : undefined)} sentiment={one.sentiment}
            />
          )}
        </For>
        <Show when={!all() && (props.list?.length ?? 0) > shown().length}><button class="link" type="button" onClick={() => setAll(true)}>Show all {props.list?.length}</button></Show>
      </div>
    </Show>
  )
}

function Words(props: { text: string | null | undefined; by: string; when?: string | null | undefined; stars?: number | null; mark?: string | undefined; sentiment?: Quote['sentiment'] | undefined; spoiler?: boolean; url?: string | null | undefined }): JSX.Element {
  const [shown, setShown] = createSignal(false)
  const [whole, setWhole] = createSignal(false)
  const isLong = () => (props.text?.length ?? 0) > 420
  return (
    <figure class="quote" data-sentiment={props.sentiment ?? undefined}>
      <Show when={props.text}>
        <Show when={!props.spoiler || shown()} fallback={<button class="spoiler" type="button" onClick={() => setShown(true)}>This one gives the story away. Show it</button>}>
          <blockquote classList={{ short: isLong() && !whole() }}>{props.text}</blockquote>
          <Show when={isLong() && !whole()}><button class="link small" type="button" onClick={() => setWhole(true)}>Read all of it</button></Show>
        </Show>
      </Show>
      <figcaption>
        <Show when={props.stars}>{(stars) => <Rated value={stars()} />}</Show>
        <Show when={props.mark}>{(mark) => <b>{mark()}</b>}</Show>
        <Show when={props.url} fallback={<span>{props.by}</span>}>{(url) => <a href={url()} target="_blank" rel="noopener noreferrer">{props.by}</a>}</Show>
        <Show when={props.when}>{(day) => <span>{dayWords(day(), today())}</span>}</Show>
      </figcaption>
    </figure>
  )
}
