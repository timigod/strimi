import type { JSX } from 'solid-js'
import { call } from '../api.ts'
import { route, watching } from '../router.ts'
import { afterWatching, refreshTitles } from './data.ts'
import { EntryEditor } from './diary-entry.tsx'
import type { EditorHandle } from './diary-entry.tsx'
import type { Diary } from './shapes.ts'
import { toast } from './toasts.tsx'

/**
 * A film that was seen to its end is written down by the server. This says so
 * once the player has closed, and offers to rate it. Home has a place of its
 * own for the same question.
 */
export default function Finished(): JSX.Element {
  let editor!: EditorHandle
  const asked = new Set<string>()
  afterWatching(async () => {
    const diary = await call<Diary>('GET', '/diary').catch(() => undefined)
    const film = diary?.pendingPrompt
    if (!film || asked.has(film.id) || watching() || route().page === 'home') return
    asked.add(film.id)
    toast(`${film.title} is in your diary`, { label: 'Rate it', run: () => editor.open(film) })
  })
  return <EntryEditor ref={(handle) => (editor = handle)} onSaved={refreshTitles} />
}
