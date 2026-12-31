import { createSignal } from 'solid-js'
import type { JSX } from 'solid-js'
import '../styles/score-notice.css'

export function ScoreNotice(props: { title?: boolean; retry: () => Promise<void>; busy?: boolean }): JSX.Element {
  const [retrying, setRetrying] = createSignal(false)
  const retry = async (): Promise<void> => {
    setRetrying(true)
    try {
      await props.retry()
    } finally {
      setRetrying(false)
    }
  }
  return (
    <div class="score-notice small">
      <p class="dim" role="status">{props.title ? 'Scores are unavailable right now.' : 'Some scores are unavailable.'}</p>
      <button type="button" class="link" disabled={retrying() || props.busy} onClick={retry}>Try again</button>
    </div>
  )
}
