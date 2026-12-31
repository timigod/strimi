import '../styles/shelf.css'
import { titleSearch } from '@strimi/core/title-search'
import { createMemo, createSignal, For, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { go } from '../router.ts'
import { capabilities, kept } from '../store.ts'
import { Empty, Failed, TitleCard, Waiting } from './cards.tsx'
import { useApi } from './data.ts'
import { ScoreNotice } from './score-notice.tsx'
import type { Kind, LibraryAnswer } from './shapes.ts'

const KINDS = [['all', 'Everything'], ['movie', 'Movies'], ['tv', 'Shows']] as const satisfies (readonly ['all' | Kind, string])[]

/** Everything in the library, to look through. */
export function ShelfGrid(props: { search?: boolean }): JSX.Element {
  const library = useApi<LibraryAnswer>(() => '/library/items')
  const [kind, setKind] = createSignal<'all' | Kind>('all')
  const [text, setText] = createSignal('')
  const shown = createMemo(() => {
    const matches = text() ? titleSearch(text()) : undefined
    return library.value?.items.filter((card) => (kind() === 'all' || card.mediaType === kind()) && (!matches || matches(card.title, card.year?.toString()) || card.aliases?.some(alias => matches(alias, card.year?.toString())))) ?? []
  })
  const searchAll = () => {
    kept.set('search', text().trim())
    go({ page: 'browse' })
  }
  const hasBoth = () => new Set(library.value?.items.map((card) => card.mediaType)).size > 1
  return (
    <Show when={library.value} fallback={library.error ? <Failed text={library.error} retry={library.refresh} /> : <Waiting shape="grid" />}>
      {(value) => (
        <Show when={value().items.length > 0} fallback={<Empty text="Nothing is in the library yet." browse={props.search === true && capabilities()?.catalog.available === true} />}>
          <div class="shelf-tools">
            <Show when={hasBoth()}>
              <div class="chips" role="group" aria-label="Kind">
                <For each={KINDS}>{([value, label]) => <button class="chip" type="button" aria-pressed={kind() === value} onClick={() => setKind(value)}>{label}</button>}</For>
              </div>
            </Show>
            <Show when={props.search && value().items.length > 8}>
              <input class="input" type="search" enterkeyhint="search" autocomplete="off" autocorrect="off" autocapitalize="off" spellcheck={false} maxlength="100" aria-label="Find in the library" placeholder="Find in the library" value={text()} onInput={(event) => setText(event.currentTarget.value)} />
            </Show>
          </div>
          <Show when={value().ratingsUnavailable}><ScoreNotice retry={library.refresh} /></Show>
          <div class="grid"><For each={shown()} fallback={
            <Show when={text().trim() && capabilities()?.catalog.available} fallback={<p class="dim nothing">Nothing here is called that.</p>}>
              <button type="button" class="button nothing" onClick={searchAll}>Search all of Strimi for "{text().trim()}"</button>
            </Show>
          }>{(card) => <TitleCard card={card} plain />}</For></div>
        </Show>
      )}
    </Show>
  )
}
