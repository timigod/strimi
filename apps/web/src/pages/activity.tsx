import { For, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import type { ActivityRow } from '../api.ts'
import { watch } from '../router.ts'
import { activity } from '../store.ts'
import { clock, Progress } from '../ui/parts.tsx'

/** Past 90% is the credits. The server draws the line there too. */
export const finished = (row: ActivityRow): boolean => row.durationMs > 0 && row.positionMs >= row.durationMs * 0.9
export const unfinished = (row: ActivityRow): boolean => !finished(row)

/** Every row, updated in place: the same buttons stay as the numbers change. */
export function ActivityRows(props: { only: (row: ActivityRow) => boolean }): JSX.Element {
  return (
    <div class="rows">
      <For each={activity.rows}>
        {(row) => (
          <Show when={props.only(row)}>
            <div class="row" data-key={row.key}>
              <div class="what">
                <span class="name">{row.title}</span>
                <Progress positionMs={row.positionMs} durationMs={row.durationMs} />
                <span class="small dim" data-part="position">
                  {finished(row) ? 'Watched' : `${clock(Math.max(0, row.durationMs - row.positionMs))} left${row.playing ? ', playing now' : ''}`}
                </span>
              </div>
              <button class="button" type="button" aria-label={`${finished(row) ? 'Watch again' : 'Resume'}: ${row.title}`} onClick={() => watch(row.key)}>
                {finished(row) ? 'Watch again' : 'Resume'}
              </button>
            </div>
          </Show>
        )}
      </For>
    </div>
  )
}
