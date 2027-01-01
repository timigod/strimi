import { seasonToOpen } from '@strimi/core/choosing'
import { dayWords, lengthOf, timeLeft } from '@strimi/core/wording'
import { createMemo, createSignal, For, onCleanup, Show, untrack } from 'solid-js'
import type { JSX } from 'solid-js'
import { ApiError, call } from '../api.ts'
import type { Refusal } from '../api.ts'
import { back, go, route, watch } from '../router.ts'
import { capabilities, messageOf, setHeading, user } from '../store.ts'
import { ScoreNotice } from '../ui/score-notice.tsx'
import { Art, Done, Failed, gapWords, labelOf, Score, Waiting } from '../ui/cards.tsx'
import { attempt, refreshTitles, every, today, useApi } from '../ui/data.ts'
import type { Answer } from '../ui/data.ts'
import { Dialog } from '../ui/dialog.tsx'
import type { DialogHandle } from '../ui/dialog.tsx'
import { EntryEditor } from '../ui/diary-entry.tsx'
import type { EditorHandle } from '../ui/diary-entry.tsx'
import * as icons from '../ui/icons.tsx'
import { share as portion } from '../ui/parts.tsx'
import { VideoProblem } from '../ui/video-problem.tsx'
import { play } from '../ui/play.ts'
import { send } from '../ui/share.ts'
import type { Card, Diary, Hub, Kind, LibraryAnswer, NextAnswer, Season, SeasonAnswer } from '../ui/shapes.ts'
import { toast } from '../ui/toasts.tsx'
import { Reviews } from './reviews.tsx'
import '../styles/title.css'

/** What the media server knows of a film or an episode, with this person's place in it. */
interface Playable {
  id: string
  resumeMs: number
  runtimeMs: number | null
  played: boolean
  seasonNumber: number | null
  episodeNumber: number | null
  overview: string | null
}

const NO_REQUEST: Hub['request'] = {
  phase: null, progress: null, done: 0, total: 0, canRetry: false, canCancel: false, canRequest: false, notOutYet: false, wished: false, message: null,
}

/** A page about something in the library that no catalog tells more about. */
function fromLibrary(card: Card, ratingsUnavailable: boolean, about: Playable | undefined, playableItemId: string | null, nextGap: NextAnswer['nextGap']): Hub {
  const itemId = card.itemId ?? null
  return {
    mediaType: card.mediaType ?? 'movie', tmdbId: card.tmdbId ?? 0, title: card.title, year: card.year ? String(card.year) : null, released: null,
    runtime: about?.runtimeMs ? about.runtimeMs / 60_000 : null, genres: [], overview: about?.overview ?? null, tagline: null,
    backdropUrl: itemId && `/api/library/image/${itemId}?kind=Backdrop&w=1280`, posterUrl: card.posterUrl ?? null, trailerKey: null, cast: [], ratings: card.ratings ?? null,
    ...(card.addedBy && { addedBy: card.addedBy }),
    library: { available: true, itemId, playableItemId, nextGap: nextGap ?? null, partial: card.partial ?? false, readyEpisodes: card.readyEpisodes ?? null, totalEpisodes: card.totalEpisodes ?? null, seasons: [] },
    ratingsUnavailable, request: NO_REQUEST, diarySummary: null,
  }
}

export default function TitlePage(): JSX.Element {
  const at = untrack(route) as { kind: Kind | 'item'; id: string }
  const inCatalog = () => at.kind !== 'item' && capabilities()?.catalog.available
  const hub = useApi<Hub>(() => (inCatalog() ? `/catalog/${at.kind}/${at.id}` : undefined))
  // The library knows less, and answers when the catalog cannot.
  const library = useApi<LibraryAnswer>(() => (capabilities() && (!inCatalog() || hub.error) ? '/library/items' : undefined))
  const card = () => library.value?.items.find((one) => (at.kind === 'item' ? one.itemId === at.id : one.mediaType === at.kind && String(one.tmdbId) === at.id))
  const next = useApi<NextAnswer>(() => (card()?.mediaType === 'tv' ? `/library/shows/${card()?.itemId}/next` : undefined))
  const playableId = () => (hub.value ? hub.value.library.playableItemId : card()?.mediaType === 'tv' ? next.value?.itemId : card()?.itemId)
  const place = useApi<Playable>(() => (playableId() ? `/titles/${playableId()}` : undefined))
  const title = createMemo((): Hub | undefined => {
    const found = card()
    return hub.value ?? (found && fromLibrary(found, library.value?.ratingsUnavailable ?? false, place.value, playableId() ?? null, next.value?.nextGap))
  })
  every(8_000, hub.refresh, () => ['queued', 'searching', 'downloading', 'importing', 'stuck'].includes(hub.value?.request.phase ?? ''))
  const isGone = () => !title() && (hub.error ?? library.error ?? (library.value && 'This title is not here any more.'))
  createMemo(() => setHeading(title()?.title))
  onCleanup(() => setHeading(undefined))
  return (
    <Show when={title()} fallback={<div class="page">{isGone() ? <Failed text={String(isGone())} retry={() => Promise.all([hub.refresh(), library.refresh()])} /> : <Waiting shape="rows" count={3} />}</div>}>
      {(one) => <Page title={one()} place={place.value} retry={hub.value ? hub.refresh : library.refresh} />}
    </Show>
  )
}

function Page(props: { retry: () => Promise<void>; title: Hub; place: Playable | undefined }): JSX.Element {
  const longest = () => Math.max(1, ...props.title.title.split(/[\s-]+/).map((word) => word.length))
  const facts = () => {
    const { year, runtime, genres, library } = props.title
    const count = props.title.mediaType === 'tv' && library.seasons.length > 0 && `${library.seasons.length} season${library.seasons.length === 1 ? '' : 's'}`
    return [year, count || (runtime && lengthOf(runtime)), genres.slice(0, 3).join(', ')].filter(Boolean)
  }
  return (
    <article class="title-page on-art">
      <header class="stage dark-room">
        <div class="backdrop" aria-hidden="true">
          <Art src={props.title.backdropUrl ?? props.title.posterUrl} name={props.title.title} words={false} eager />
        </div>
        <div class="title-head">
          <div class="poster"><Art src={props.title.posterUrl} name={props.title.title} eager /></div>
          <div class="title-words">
            <h1 style={{ '--longest': longest() }}>{props.title.title}</h1>
            <p class="facts"><For each={facts()}>{(fact) => <span>{fact}</span>}</For></p>
            <Show when={props.title.addedBy}>{(name) => <p class="small dim">Added by {name()}</p>}</Show>
          </div>
          <div class="title-do">
            <Actions title={props.title} place={props.place} />
          </div>
        </div>
      </header>
      <div class="page">
        <div class="about">
          <Show when={props.title.overview}><p class="overview">{props.title.overview}</p></Show>
          <Scores title={props.title} />
          <Show when={props.title.ratingsUnavailable}>
            <ScoreNotice title retry={props.retry} />
          </Show>
        </div>
        <Show when={props.title.mediaType === 'movie' && props.title.tmdbId > 0 && props.title.library.available}>
          <VideoProblem target={{ mediaType: 'movie', tmdbId: props.title.tmdbId }} />
        </Show>
        <Show when={props.title.mediaType === 'tv'}><Seasons title={props.title} place={props.place} /></Show>
        <Show when={props.title.cast.length > 0}>
          <section class="section" aria-label="Cast">
            <h2>Cast</h2>
            <ul class="cast rail">
              <For each={props.title.cast}>
                {(person) => (
                  <li>
                    <Show when={person.photoUrl}>{(url) => <img src={url()} alt="" loading="lazy" />}</Show>
                    <b>{person.name}</b>
                    <span>{person.character}</span>
                  </li>
                )}
              </For>
            </ul>
          </section>
        </Show>
        <Show when={props.title.tmdbId > 0}><Reviews title={props.title} /></Show>
      </div>
    </article>
  )
}

function Scores(props: { title: Hub }): JSX.Element {
  return (
    <Show when={props.title.ratings}>
      {(ratings) => (
        <dl class="scores">
          <Show when={ratings().score != null}><div class="ours"><dt>Score</dt><dd><Score of={ratings()} /></dd></div></Show>
          <Show when={ratings().metacritic != null}><div><dt>Metacritic</dt><dd>{ratings().metacritic}</dd></div></Show>
          <Show when={ratings().rottenTomatoes != null}><div><dt>Rotten Tomatoes</dt><dd>{ratings().rottenTomatoes}%</dd></div></Show>
        </dl>
      )}
    </Show>
  )
}

function Add(props: { body: object; season?: string; join?: boolean }): JSX.Element {
  let full!: DialogHandle
  const [busy, setBusy] = createSignal(false)
  const [refusal, setRefusal] = createSignal('')
  const add = async (): Promise<void> => {
    setBusy(true)
    try {
      await call('POST', '/requests', props.body)
    } catch (error) {
      const { answer } = error as Refusal
      const isFull = error instanceof ApiError && error.status === 409
        && (error.code === 'unwatched_limit' || (answer as { code?: string } | undefined)?.code === 'unwatched_limit')
      if (isFull) {
        setRefusal(messageOf(error))
        full.open()
      } else toast(messageOf(error))
    }
    refreshTitles()
    setBusy(false)
  }
  return (
    <>
      <button class="button" classList={{ 'primary main': !props.season }} type="button" disabled={busy()} onClick={add}>
        <icons.Plus /> {props.join ? 'I want this too' : props.season ? `Get ${props.season}` : 'Add to Strimi'}
      </button>
      <Dialog label="You have a few waiting" ref={(handle) => (full = handle)}>
        <p>{refusal()}</p>
        <div class="buttons"><button class="button primary" type="button" onClick={() => (full.close(), go({ page: 'library' }))}>See what is waiting</button></div>
      </Dialog>
    </>
  )
}

function Actions(props: { title: Hub; place: Playable | undefined }): JSX.Element {
  let editor!: EditorHandle
  let removal!: DialogHandle
  const [busy, setBusy] = createSignal(false)
  const which = () => ({ mediaType: props.title.mediaType, tmdbId: props.title.tmdbId })
  const request = () => props.title.request
  const here = () => props.title.library.available
  const asks = () => capabilities()?.requests.available === true

  const gap = () => props.title.library.playableItemId ? undefined : props.title.library.nextGap
  const verb = () => {
    const at = props.place
    const episode = props.title.mediaType === 'tv' && at?.seasonNumber ? ` S${at.seasonNumber} E${at.episodeNumber}` : ''
    return `${at?.resumeMs ? 'Resume' : 'Watch'}${episode}`
  }
  const start = (): void => {
    const id = props.title.library.playableItemId
    if (id) watch(id, props.title.title, which())
    else void play({ ...which(), itemId: props.title.library.itemId, title: props.title.title })
  }
  const act = async (run: () => Promise<unknown>, said?: string): Promise<void> => {
    setBusy(true)
    const done = await attempt(run)
    refreshTitles()
    setBusy(false)
    if (done !== undefined && said) toast(said)
  }
  const shareIt = async (from: HTMLElement): Promise<void> => {
    const { title, year, overview, posterUrl } = props.title
    const posterPath = posterUrl?.startsWith('/api/catalog/') ? posterUrl.slice(posterUrl.lastIndexOf('/')) : undefined
    const answer = await attempt(() => call<{ url: string }>('POST', '/share', { ...which(), title, ...(year && { year }), ...(overview && { overview }), ...(posterPath && { posterPath }) }))
    if (answer) await send(title, answer.url, from)
  }
  const logIt = async (): Promise<void> => {
    const { diarySummary, tmdbId, title, year, posterUrl } = props.title
    const known = diarySummary && (await attempt(() => call<Pick<Diary, 'entries'>>('GET', `/diary/title/${tmdbId}`)))
    const entry = known?.entries.find((one) => one.id === diarySummary?.entryId)
    editor.open(entry ?? { tmdbId, title, year, poster: posterUrl?.startsWith('/api/catalog/') ? posterUrl : null })
  }
  const remove = async (): Promise<void> => {
    setBusy(true)
    const { title, library } = props.title
    const done = await attempt(() => call('POST', '/owner/media/remove', { mediaType: props.title.mediaType, ...(props.title.tmdbId && { tmdbId: props.title.tmdbId }), ...(library.itemId && { itemId: library.itemId }) }).finally(removal.close))
    setBusy(false)
    if (!done) return
    refreshTitles()
    toast(`${title} was removed`)
    back()
  }
  const isComing = () => (!here() || props.title.library.seasons.some((season) => season.refilling))
    && request().phase !== null && request().phase !== 'upcoming' && request().phase !== 'ready'
  const wait = () => {
    const { phase, secondsLeft } = request()
    return phase === 'downloading' && secondsLeft != null && secondsLeft > 0 ? `About ${lengthOf(secondsLeft / 60)} left` : undefined
  }
  return (
    <>
      <Show when={gap()}>
        {(at) => <div class="coming" role="status"><b>{at().phase === 'acquiring' ? `Getting ${labelOf(at())}` : `${labelOf(at())} is not ready yet`}</b></div>}
      </Show>
      <Show when={here() && !gap()}>
        <button class="button primary main" type="button" onClick={start}><icons.Play /> {verb()}</button>
        <Show when={props.place?.resumeMs && props.place.runtimeMs ? props.place : undefined}>
          {(at) => (
            <div class="so-far">
              <Done share={portion(at().resumeMs, at().runtimeMs ?? 0)} />
              <span class="small dim">{timeLeft(at().resumeMs, at().runtimeMs ?? 0)}</span>
            </div>
          )}
        </Show>
      </Show>
      <Show when={!here() && !request().phase && request().canRequest && !request().notOutYet && asks()}>
        <Add body={which()} />
      </Show>
      <Show when={request().canJoin && asks()}>
        <Add join body={{ ...which(), join: true }} />
      </Show>
      <Show when={isComing()}>
        <div class="coming" role="status">
          <b>{request().message}</b>
          <Show when={wait()}>{(words) => <span class="dim">{words()}</span>}</Show>
          <Show when={request().progress}>{(progress) => <Done share={portion(progress(), 100)} />}</Show>
        </div>
      </Show>
      <Show when={!here() && (request().notOutYet || request().phase === 'upcoming')}>
        <div class="coming"><b>Not out yet</b><Show when={props.title.released}>{(day) => <span class="dim">{dayWords(day(), today())}</span>}</Show></div>
      </Show>
      <div class="tools">
        <Show when={request().canRetry || gap()?.canRetry}>
          <button type="button" disabled={busy()} onClick={() => void act(() => call('POST', '/requests/retry', which()), 'Looking for it again')}><icons.Again /><span>Check again</span></button>
        </Show>
        <Show when={request().canWithdraw && !request().canCancel}>
          <button type="button" disabled={busy()} onClick={() => void act(() => call('POST', '/requests/cancel', which()), 'You left the request')}><icons.Close /><span>Leave request</span></button>
        </Show>
        <Show when={request().canCancel}>
          <button type="button" disabled={busy()} onClick={() => void act(() => call('POST', '/requests/cancel', which()), 'Request cancelled')}><icons.Close /><span>Cancel request</span></button>
        </Show>
        <Show when={!here() && props.title.tmdbId > 0 && (request().phase || request().notOutYet || !asks())}>
          <button type="button" aria-pressed={request().wished} disabled={busy()} onClick={() => void act(() => call('POST', '/requests/notify', { ...which(), enabled: !request().wished }), request().wished ? 'You will not hear about it' : 'You will hear when it is ready')}>
            <icons.Bell /><span>Tell me</span>
          </button>
        </Show>
        <Show when={props.title.trailerKey}>
          {(key) => <a href={`https://www.youtube.com/watch?v=${key()}`} target="_blank" rel="noopener noreferrer"><icons.Film /><span>Trailer</span></a>}
        </Show>
        <Show when={props.title.tmdbId > 0}>
          <button type="button" onClick={(event) => void shareIt(event.currentTarget)}><icons.Share /><span>Share</span></button>
          <Show when={props.title.mediaType === 'movie' && !request().notOutYet}>
            <button type="button" aria-pressed={props.title.diarySummary !== null} onClick={logIt}><icons.Diary /><span>{props.title.diarySummary ? 'In your diary' : 'Seen it'}</span></button>
          </Show>
        </Show>
        <Show when={user()?.isOwner && here()}>
          <button type="button" onClick={() => removal.open()}><icons.Bin /><span>Remove</span></button>
        </Show>
      </div>
      <EntryEditor ref={(handle) => (editor = handle)} onSaved={refreshTitles} />
      <Dialog label={`Remove ${props.title.title}?`} ref={(handle) => (removal = handle)}>
        <p>This deletes the files for everyone. Strimi can only remove titles when it manages all their files and nobody is watching.</p>
        <div class="buttons">
          <button class="button danger" type="button" disabled={busy()} onClick={remove}>Remove from Strimi</button>
          <button class="button" type="button" onClick={() => removal.close()}>Keep it</button>
        </div>
      </Dialog>
    </>
  )
}

function Seasons(props: { title: Hub; place: Playable | undefined }): JSX.Element {
  const seriesId = () => props.title.library.itemId
  const known = useApi<{ seasons: Season[] }>(() => (seriesId() ? `/library/shows/${seriesId()}/seasons` : undefined))
  /** The catalog has the seasons that are not here. The library knows what has been seen of the others. */
  const seasons = createMemo(() => {
    const here = known.value?.seasons ?? []
    if (props.title.library.seasons.length === 0) return here
    return props.title.library.seasons.map((season) => ({ ...season, watchedCount: here.find((one) => one.seasonNumber === season.seasonNumber)?.watchedCount ?? 0 }))
  })
  const [chosen, setChosen] = createSignal<number>()
  const season = () => {
    const wanted = chosen() ?? props.place?.seasonNumber ?? props.title.library.nextGap?.seasonNumber
    return seasons().find((one) => one.seasonNumber === wanted)
      ?? seasonToOpen(seasons().map((one) => ({ ...one, availableCount: one.availableCount ?? 0, watchedCount: one.watchedCount ?? 0 })))
  }
  /** One season that can neither be watched nor told about says nothing. */
  const listEpisodes = () => Boolean(season()?.availableCount || (props.title.library.nextGap && props.title.library.nextGap.seasonNumber === season()?.seasonNumber))
  const hasSomething = () => season()?.status === 'partial' || seasons().length > 1 || listEpisodes() || season()?.released === false || season()?.status === 'requested' || (season()?.status === 'none' && props.title.library.available && capabilities()?.requests.available)
  const episodes = useApi<SeasonAnswer>(() => {
    const at = season()
    return seriesId() && at && listEpisodes() ? `/library/shows/${seriesId()}/seasons/${at.seasonNumber}` : undefined
  })
  return (
    <Show when={hasSomething() ? season() : undefined}>
      {(open) => (
        <section class="section" aria-label="Episodes">
          <Show when={seasons().length > 1} fallback={<h2>{open().name}</h2>}>
            <h2>Episodes</h2>
            <div class="chips" role="group" aria-label="Seasons">
              <For each={seasons()}>
                {(one) => <button class="chip" type="button" aria-pressed={one.seasonNumber === open().seasonNumber} onClick={() => setChosen(one.seasonNumber)}>{one.name}</button>}
              </For>
            </div>
          </Show>
          <SeasonState title={props.title} season={open()} />
          <Show when={listEpisodes()}><Episodes tmdbId={props.title.tmdbId} season={open().seasonNumber} of={props.title.title} answer={episodes} /></Show>
        </section>
      )}
    </Show>
  )
}

/** How much of a season is here, and what can be done about the rest. */
function SeasonState(props: { title: Hub; season: Season }): JSX.Element {
  const words = () => {
    const { availableCount, episodeCount, released, airDate, status } = props.season
    if (availableCount && availableCount > 0) return availableCount < episodeCount ? `${availableCount} of ${episodeCount} episodes are ready` : undefined
    if (status === 'partial') return 'Some episodes are missing'
    if (released === false) return airDate ? `Starts ${dayWords(airDate, today())}` : 'Not out yet'
    return status === 'requested' ? 'On its way' : undefined
  }
  const partial = () => props.season.status === 'partial' || (props.season.status === 'none' && Boolean(props.season.availableCount))
  const canGet = () => !props.season.refilling && (partial() || props.season.status === 'none') && props.season.released !== false
    && props.title.tmdbId > 0 && props.title.library.available && capabilities()?.requests.available
  return (
    <>
      <Show when={words()}>{(text) => <p class="season-state">{text()}</p>}</Show>
      <Show when={canGet()}><div class="buttons"><Add season={partial() ? 'remaining episodes' : props.season.name} body={{ mediaType: 'tv', tmdbId: props.title.tmdbId, seasons: [props.season.seasonNumber] }} /></div></Show>
    </>
  )
}

function Episodes(props: { tmdbId: number; season: number; of: string; answer: Answer<SeasonAnswer> }): JSX.Element {
  return (
    <Show when={props.answer.value} fallback={props.answer.error ? <Failed text={props.answer.error} retry={props.answer.refresh} /> : <Waiting shape="rows" count={3} />}>
      {(value) => (
        <ol class="episodes">
          <For each={[...value().episodes, ...(value().missingEpisodes ?? [])].sort((a, b) => (a.episodeNumber ?? 0) - (b.episodeNumber ?? 0))}>
            {(episode) => 'phase' in episode ? (
              <li class="episode-gap">
                <b>{episode.episodeNumber}. {episode.name || `Episode ${episode.episodeNumber}`}</b> · {gapWords(episode.phase)}
              </li>
            ) : (
              <li>
                <button type="button" class="episode" aria-label={`${episode.positionMs ? 'Resume' : 'Watch'} episode ${episode.episodeNumber}, ${episode.name}`} onClick={() => watch(episode.itemId, props.of, { mediaType: 'tv', tmdbId: props.tmdbId, seasonNumber: props.season, ...(episode.episodeNumber != null && { episodeNumber: episode.episodeNumber }) })}>
                  <div class="wide">
                    <Art src={episode.stillUrl} name={episode.name ?? props.of} words={false} />
                    <span class="glyph"><icons.Play /></span>
                    <Show when={episode.positionMs > 0}><Done share={portion(episode.positionMs, episode.durationMs)} /></Show>
                  </div>
                  <div class="episode-words">
                    <h3>{episode.episodeNumber}. {episode.name}</h3>
                    <span class="meta">
                      {episode.positionMs > 0 ? timeLeft(episode.positionMs, episode.durationMs) : lengthOf(episode.durationMs / 60_000)}
                      <Show when={episode.played}><span class="seen"><icons.Check /> Watched</span></Show>
                    </span>
                    <p>{episode.overview}</p>
                  </div>
                </button>
                <Show when={props.tmdbId > 0 && episode.episodeNumber != null}>
                  <VideoProblem target={{ mediaType: 'tv', tmdbId: props.tmdbId, seasonNumber: props.season, episodeNumber: episode.episodeNumber! }} />
                </Show>
              </li>
            )}
          </For>
        </ol>
      )}
    </Show>
  )
}
