import type { Route } from '@strimi/core/routes'
import { pathTo } from '@strimi/core/routes'
import { availability, timeLeft } from '@strimi/core/wording'
import { createEffect, createSignal, For, on, onCleanup, onMount, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { go, leftBehind, onLinkClick, watch } from '../router.ts'
import { Next, Play } from './icons.tsx'
import { share } from './parts.tsx'
import type { Card, Going, Rating } from './shapes.ts'
import '../styles/ui.css'

/** A colour that belongs to a title for good, made from its name. */
export function hueOf(name: string): number {
  let hash = 7
  for (const character of name) hash = (hash * 31 + (character.codePointAt(0) ?? 0)) % 9973
  return hash % 360
}

/** A picture that fades in, over a colour of the title's own until it is there. */
export function Art(props: { src: string | null | undefined; name: string; class?: string; eager?: boolean; words?: boolean }): JSX.Element {
  const [state, setState] = createSignal<'waiting' | 'here' | 'gone'>('waiting')
  let image: HTMLImageElement | undefined
  createEffect(on(() => props.src, () => setState(image?.complete && image.naturalWidth > 0 ? 'here' : 'waiting')))
  return (
    <div class={`art ${props.class ?? ''}`} style={{ '--hue': hueOf(props.name) }}>
      <Show when={(!props.src || state() === 'gone') && props.words !== false}><span class="art-words">{props.name}</span></Show>
      <Show when={props.src}>
        {(src) => (
          <img
            ref={(element) => (image = element)} src={src()} alt="" decoding="async" draggable={false} loading={props.eager ? 'eager' : 'lazy'}
            data-state={state()} onLoad={() => setState('here')} onError={() => setState('gone')}
          />
        )}
      </Show>
    </div>
  )
}

export const Score = (props: { of: Rating | null | undefined }): JSX.Element => (
  <Show when={props.of?.score != null}>
    <span class="score" data-tier={props.of?.tier} title="From critics and audiences">{props.of?.score}</span>
  </Show>
)

export function routeOf(card: Pick<Card, 'mediaType' | 'tmdbId' | 'itemId'>): Route {
  if (card.tmdbId && card.mediaType) return { page: 'title', kind: card.mediaType, id: String(card.tmdbId) }
  return { page: 'title', kind: 'item', id: card.itemId ?? '' }
}

/** After Back, a keyboard goes on from the title that was open. */
function comeBackTo(link: HTMLAnchorElement): void {
  if (link.pathname === leftBehind && document.activeElement === document.body) link.focus({ preventScroll: true })
}

/** `plain` leaves out that a title is ready, where everything is. */
export function TitleCard(props: { card: Card; plain?: boolean; eager?: boolean }): JSX.Element {
  const state = () => {
    const words = availability({ inLibrary: true, ...props.card })
    return words === 'Ready' && props.plain ? undefined : words
  }
  return (
    <a class="title-card" ref={(link) => onMount(() => comeBackTo(link))} href={pathTo(routeOf(props.card))} onClick={(event) => onLinkClick(event, routeOf(props.card))}>
      <div class="poster">
        <Art src={props.card.posterUrl} name={props.card.title} eager={props.eager === true} />
        <Score of={props.card.ratings} />
      </div>
      <span class="name">{props.card.title}</span>
      <Show when={state()} fallback={<span class="meta">{props.card.year}</span>}>
        {(words) => <span class="meta" data-ready={words().startsWith('Ready')}>{words()}</span>}
      </Show>
      <Show when={props.card.addedBy}>{(name) => <span class="meta by">Added by {name()}</span>}</Show>
    </a>
  )
}

export const blocked = (going: Going | undefined): boolean => Boolean(going && (!going.itemId || going.playable === false || going.gap))
export const gapWords = (phase?: string): string => phase === 'acquiring' ? 'Getting it' : 'Not ready yet'
export const labelOf = (at: { seasonNumber: number; episodeNumber: number }): string => `S${at.seasonNumber} E${at.episodeNumber}`

/** A missing episode opens the series without starting a stream. */
export function GoingCard(props: { going: Going; extra?: JSX.Element }): JSX.Element {
  const left = () => (props.going.resumeMs && props.going.durationMs ? timeLeft(props.going.resumeMs, props.going.durationMs) : undefined)
  const under = () => {
    const { gap, label, episodeName } = props.going
    const parts = blocked(props.going) ? [gap ? labelOf(gap) : label, gapWords(gap?.phase)] : [label, left() ?? episodeName]
    return parts.filter(Boolean).join(' · ')
  }
  const open = () => {
    const { itemId, seriesId, title } = props.going
    if (itemId && !blocked(props.going)) watch(itemId, title, props.going.tmdbId ? { mediaType: props.going.mediaType, tmdbId: props.going.tmdbId } : undefined)
    else go(routeOf({ ...props.going, itemId: seriesId ?? itemId ?? null }))
  }
  return (
    <div class="going">
      <button class="going-play" type="button" aria-label={blocked(props.going) ? `${props.going.title}, ${under()}, See episodes` : `${left() ? 'Resume' : 'Play'} ${props.going.title}${props.going.label ? `, ${props.going.label}` : ''}`} onClick={open}>
        <div class="wide">
          <Art src={props.going.imageUrl} name={props.going.title} words={false} />
          <Show when={!blocked(props.going)}><span class="glyph"><Play /></span></Show>
          <Show when={props.going.progress}>{(progress) => <Done share={share(progress(), 100)} />}</Show>
        </div>
        <span class="name">{props.going.title}</span>
        <span class="meta">{under()}</span>
      </button>
      {props.extra}
    </div>
  )
}

export const Done = (props: { share: string }): JSX.Element => (
  <span class="done" aria-hidden="true"><span style={{ '--done': props.share }} /></span>
)

/** A row that goes on past the edge. A mouse gets arrows, a finger just pulls. */
export function Rail(props: { name: string; wide?: boolean; extra?: JSX.Element; children: JSX.Element }): JSX.Element {
  let rail!: HTMLDivElement
  const [ends, setEnds] = createSignal({ start: true, end: true })
  const look = (): void => void setEnds({ start: rail.scrollLeft < 8, end: rail.scrollLeft > rail.scrollWidth - rail.clientWidth - 8 })
  onMount(() => {
    let frame = 0
    const later = (): void => {
      if (!frame) frame = requestAnimationFrame(() => ((frame = 0), look()))
    }
    const observer = new ResizeObserver(later)
    observer.observe(rail)
    const changes = new MutationObserver(later)
    changes.observe(rail, { childList: true })
    onCleanup(() => (cancelAnimationFrame(frame), observer.disconnect(), changes.disconnect()))
  })
  const move = (way: number) => () => rail.scrollBy({ left: way * rail.clientWidth * 0.85, behavior: 'smooth' })
  return (
    <section class="section" aria-label={props.name}>
      <header class="section-head">
        <h2>{props.name}</h2>
        {props.extra}
        <Show when={!ends().start || !ends().end}>
          <div class="arrows">
            <button class="round back" type="button" tabindex="-1" aria-label={`Scroll ${props.name} left`} disabled={ends().start} onClick={move(-1)}><Next /></button>
            <button class="round" type="button" tabindex="-1" aria-label={`Scroll ${props.name} right`} disabled={ends().end} onClick={move(1)}><Next /></button>
          </div>
        </Show>
      </header>
      <div class="rail" classList={{ 'rail-wide': props.wide === true }} ref={rail} onScroll={look}>
        {props.children}
      </div>
    </section>
  )
}

/** Grey shapes where things will be. They only show when the answer takes a moment. */
export const Waiting = (props: { shape: 'rail' | 'grid' | 'rows'; count?: number }): JSX.Element => (
  <div class={`waiting ${props.shape === 'rail' ? 'rail' : props.shape}`} role="status" aria-label="Loading">
    <For each={Array.from({ length: props.count ?? 9 })}>{() => <div class="blank" />}</For>
  </div>
)

export const Failed = (props: { text: string; retry: () => unknown }): JSX.Element => (
  <div class="empty">
    <p>{props.text}</p>
    <button class="button" type="button" onClick={() => void props.retry()}>Try again</button>
  </div>
)

export const Empty = (props: { text: string; browse?: boolean; children?: JSX.Element }): JSX.Element => (
  <div class="empty">
    <p>{props.text}</p>
    {props.children}
    <Show when={props.browse}>
      <button class="button primary" type="button" onClick={() => go({ page: 'browse' })}>Find something</button>
    </Show>
  </div>
)

export function Tabs<T extends string>(props: { label: string; tabs: readonly (readonly [T, string])[]; value: T; onChange: (value: T) => void }): JSX.Element {
  return (
    <div class="tabs" role="group" aria-label={props.label}>
      <For each={props.tabs}>
        {([value, label]) => <button type="button" aria-pressed={props.value === value} onClick={() => props.onChange(value)}>{label}</button>}
      </For>
    </div>
  )
}
