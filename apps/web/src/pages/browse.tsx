import { createMemo, createSignal, For, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { titles } from '../store.ts'
import { TitleCard } from '../ui/parts.tsx'
import { Empty } from './home.tsx'

const [query, setQuery] = createSignal('')
const plain = (text: string): string => text.normalize('NFKD').replace(/\p{M}/gu, '').toLowerCase()

export function Browse(): JSX.Element {
  const found = createMemo(() => {
    const words = plain(query()).split(/\s+/).filter(Boolean)
    return titles.list.filter((title) => words.every((word) => plain(title.title).includes(word)))
  })
  return (
    <div class="page">
      <h1>Browse</h1>
      <Show when={titles.list.length > 0} fallback={<Empty />}>
        <input class="input" type="search" enterkeyhint="search" autocomplete="off" aria-label="Search titles" placeholder="Search titles" value={query()} onInput={(event) => setQuery(event.currentTarget.value)} />
        <Show when={found().length > 0} fallback={<p class="dim">Nothing here is called that.</p>}>
          <div class="grid">
            <For each={found()}>{(title) => <TitleCard title={title} />}</For>
          </div>
        </Show>
      </Show>
    </div>
  )
}
