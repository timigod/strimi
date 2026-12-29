import { createMemo, createSignal, For, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { capabilities } from '../store.ts'
import { Empty, Failed, TitleCard, Waiting } from './cards.tsx'
import { useApi } from './data.ts'
import type { Card, Kind } from './shapes.ts'

const KINDS = [['all', 'Everything'], ['movie', 'Movies'], ['tv', 'Shows']] as const satisfies (readonly ['all' | Kind, string])[]
const plain = (text: string): string => text.normalize('NFKD').replace(/\p{M}/gu, '').toLowerCase()

/** Everything in the library, to look through. */
export function ShelfGrid(props: { search?: boolean }): JSX.Element {
  const library = useApi<{ items: Card[] }>(() => '/library/items')
  const [kind, setKind] = createSignal<'all' | Kind>('all')
  const [text, setText] = createSignal('')
  const shown = createMemo(() => {
    const words = plain(text()).split(/\s+/).filter(Boolean)
    return library.value?.items.filter((card) => (kind() === 'all' || card.mediaType === kind()) && words.every((word) => plain(card.title).includes(word))) ?? []
  })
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
              <input class="input" type="search" enterkeyhint="search" autocomplete="off" aria-label="Find in the library" placeholder="Find in the library" value={text()} onInput={(event) => setText(event.currentTarget.value)} />
            </Show>
          </div>
          <div class="grid"><For each={shown()} fallback={<p class="dim nothing">Nothing here is called that.</p>}>{(card) => <TitleCard card={card} plain />}</For></div>
        </Show>
      )}
    </Show>
  )
}
