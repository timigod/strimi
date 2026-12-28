import { Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { activity } from '../store.ts'
import { go } from '../router.ts'
import { ActivityRows, finished, unfinished } from './activity.tsx'

export function Library(): JSX.Element {
  return (
    <div class="page narrow">
      <h1>Library</h1>
      <Show when={activity.rows.length > 0} fallback={<Start />}>
        <Show when={activity.rows.some(unfinished)}>
          <section class="section" aria-label="In progress">
            <h2>In progress</h2>
            <ActivityRows only={unfinished} />
          </section>
        </Show>
        <Show when={activity.rows.some(finished)}>
          <section class="section" aria-label="Watched">
            <h2>Watched</h2>
            <ActivityRows only={finished} />
          </section>
        </Show>
      </Show>
    </div>
  )
}

function Start(): JSX.Element {
  return (
    <div class="card">
      <p>What you watch is kept here, with your place in it.</p>
      <div class="buttons">
        <button class="button primary" type="button" onClick={() => go('browse')}>Find something</button>
      </div>
    </div>
  )
}
