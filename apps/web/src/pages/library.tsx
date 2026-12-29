import { keepOrder } from '@strimi/core/interaction-contract'
import { pathTo } from '@strimi/core/routes'
import { dayWords, lengthOf, roomLeft } from '@strimi/core/wording'
import { createEffect, createMemo, createSignal, For, on, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { createStore, reconcile } from 'solid-js/store'
import { call } from '../api.ts'
import type { ActivityRow } from '../api.ts'
import { onLinkClick, query, setSearch, watch } from '../router.ts'
import { activity, capabilities } from '../store.ts'
import { Art, Done, Empty, routeOf, Tabs } from '../ui/cards.tsx'
import { attempt, refreshTitles, every, today, useApi } from '../ui/data.ts'
import { Again, Close, Play } from '../ui/icons.tsx'
import { clock, share } from '../ui/parts.tsx'
import { play } from '../ui/play.ts'
import type { Tracked, Tracker } from '../ui/shapes.ts'
import { ShelfGrid } from '../ui/shelf-grid.tsx'
import { toast } from '../ui/toasts.tsx'
import '../styles/library.css'

const VIEWS = [['titles', 'Titles'], ['history', 'History']] as const

export default function Library(): JSX.Element {
  const view = () => (new URLSearchParams(query()).get('show') === 'history' ? 'history' : 'titles')
  return (
    <div class="page">
      <h1>Library</h1>
      <Show when={capabilities()?.requests.available}><Requests /></Show>
      <Tabs label="What to show" tabs={VIEWS} value={view()} onChange={(next) => setSearch(next === 'history' ? '?show=history' : '')} />
      <Show when={view() === 'history'} fallback={<ShelfGrid search />}><History /></Show>
    </div>
  )
}

/** More than this and the shelf below would be out of sight. */
const FEW = 5

const keyed = (item: Tracked) => ({ ...item, key: `${item.mediaType}:${item.tmdbId}` })

/** What is on its way. Rows keep their place while their numbers change. */
function Requests(): JSX.Element {
  const answer = useApi<Tracker>(() => '/requests/activity')
  const [shown, setShown] = createStore<{ rows: ReturnType<typeof keyed>[] }>({ rows: [] })
  createEffect(on(() => answer.value && JSON.stringify(answer.value.items), () => {
    setShown('rows', reconcile(keepOrder(shown.rows, (answer.value?.items ?? []).map(keyed)), { key: 'key' }))
  }))
  every(5_000, answer.refresh)
  const [all, setAll] = createSignal(false)
  const room = () => answer.value && roomLeft(answer.value.unwatchedCount, answer.value.unwatchedLimit)
  return (
    <Show when={shown.rows.length > 0 || room()}>
      <section class="section" aria-label="Requests">
        <h2>Requests</h2>
        <Show when={room()}>{(words) => <p class="room">{words()}</p>}</Show>
        <ul class="requests"><For each={shown.rows}>{(item, index) => <Show when={all() || index() < FEW}><Request item={item} /></Show>}</For></ul>
        <Show when={!all() && shown.rows.length > FEW}><button class="link all" type="button" onClick={() => setAll(true)}>Show all {shown.rows.length}</button></Show>
      </section>
    </Show>
  )
}

function Request(props: { item: Tracked }): JSX.Element {
  const [busy, setBusy] = createSignal(false)
  const to = () => routeOf(props.item)
  const words = createMemo((): string => {
    const { phase, message, itemId, mediaType, done, total, secondsLeft, released } = props.item
    if (itemId && mediaType === 'tv' && done > 0 && done < total) return `${phase === 'ready' ? 'Ready' : message} · ${done} of ${total} episodes`
    if (phase === 'ready') return 'Ready to watch'
    if (phase === 'downloading' && secondsLeft) return `About ${lengthOf(secondsLeft / 60)} left`
    if (phase === 'upcoming' && released) return `Not out yet · ${dayWords(released, today())}`
    return message ?? ''
  })
  const act = (path: string, said: string) => async (): Promise<void> => {
    setBusy(true)
    const { mediaType, tmdbId } = props.item
    if (await attempt(() => call('POST', path, { mediaType, tmdbId }))) toast(said)
    refreshTitles()
    setBusy(false)
  }
  return (
    <li class="request" data-phase={props.item.phase}>
      <a class="request-title" href={pathTo(to())} onClick={(event) => onLinkClick(event, to())}>
        <div class="poster"><Art src={props.item.posterUrl} name={props.item.title} words={false} /></div>
        <span class="what">
          <b>{props.item.title}</b>
          <span class="state" data-ready={props.item.itemId !== null}>{words()}</span>
          <Show when={props.item.phase === 'downloading'}><Done share={share(props.item.progress ?? 0, 100)} /></Show>
          <Show when={props.item.addedBy}>{(name) => <span>Added by {name()}</span>}</Show>
        </span>
      </a>
      <Show when={props.item.itemId}>
        <button class="button primary" type="button" aria-label={`Watch ${props.item.title}`} onClick={() => void play(props.item)}><Play /> Watch</button>
      </Show>
      <Show when={!props.item.itemId && props.item.canCancel && !props.item.canRetry}>
        <button class="round" type="button" disabled={busy()} aria-label={`Cancel request for ${props.item.title}`} onClick={act('/requests/cancel', 'Request cancelled')}><Close /></button>
      </Show>
      <Show when={props.item.canWithdraw && !props.item.canCancel}>
        <div class="request-do"><button class="button" type="button" disabled={busy()} onClick={act('/requests/cancel', 'You left the request')}>Leave request</button></div>
      </Show>
      <Show when={props.item.canRetry || (props.item.itemId && props.item.canCancel)}>
        <div class="request-do">
          <Show when={props.item.canRetry}><button class="button" type="button" disabled={busy()} onClick={act('/requests/retry', 'Looking for it again')}><Again /> Check again</button></Show>
          <Show when={props.item.canCancel}><button class="button" type="button" disabled={busy()} aria-label={`Cancel request for ${props.item.title}`} onClick={act('/requests/cancel', 'Request cancelled')}><Close /> Cancel request</button></Show>
        </div>
      </Show>
    </li>
  )
}

/** Past 90% is the credits. The server draws the line there too. */
const finished = (row: ActivityRow): boolean => row.durationMs > 0 && row.positionMs >= row.durationMs * 0.9

/** Every row, updated in place: the same buttons stay as the numbers change. */
function History(): JSX.Element {
  const [shown, setShown] = createStore<{ rows: ActivityRow[] }>({ rows: [] })
  createEffect(on(activity, (rows) => setShown('rows', reconcile(keepOrder(shown.rows, rows), { key: 'key' }))))
  return (
    <div class="rows">
      <For each={shown.rows} fallback={<Empty text="What you watch is kept here, with your place in it." browse />}>
        {(row) => (
          <div class="row" data-key={row.key}>
            <div class="wide">
              <Art src={`/api/library/image/${row.key}?kind=Backdrop&maxWidth=320`} name={row.title} words={false} />
              <Show when={!finished(row)}><Done share={share(row.positionMs, row.durationMs)} /></Show>
            </div>
            <div class="what">
              <b>{row.title}</b>
              <span data-part="position">{finished(row) ? 'Watched' : `${clock(Math.max(0, row.durationMs - row.positionMs))} left${row.playing ? ', playing now' : ''}`}</span>
            </div>
            <button class="button" type="button" aria-label={`${finished(row) ? 'Watch again' : 'Resume'}: ${row.title}`} onClick={() => watch(row.key, row.title)}>
              {finished(row) ? 'Watch again' : 'Resume'}
            </button>
          </div>
        )}
      </For>
    </div>
  )
}
