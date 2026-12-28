import { For, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { watch } from '../router.ts'
import { activity, capabilities, titleOf, titles } from '../store.ts'
import { Play } from '../ui/icons.tsx'
import { hueOf, Progress, TitleCard } from '../ui/parts.tsx'
import { ActivityRows, unfinished } from './activity.tsx'

export function Home(): JSX.Element {
  const started = () => activity.rows.find(unfinished)
  /** What was being watched, or else the first title there is. */
  const featured = () => {
    const row = started()
    const title = row ? titleOf(row.key) : titles.list[0]
    return row
      ? { id: row.key, name: row.title, overview: title?.overview, row }
      : title && { id: title.id, name: title.title, overview: title.overview, row: undefined }
  }
  return (
    <div class="page">
      <Show when={featured()} fallback={<Empty />}>
        {(item) => (
          <section class="hero" style={{ '--hue': hueOf(item().name) }}>
            <h1>{item().name}</h1>
            <Show when={item().overview}>{(text) => <p class="overview">{text()}</p>}</Show>
            <Show when={item().row}>{(row) => <Progress positionMs={row().positionMs} durationMs={row().durationMs} />}</Show>
            <button class="button primary" type="button" onClick={() => watch(item().id)}>
              <Play /> {item().row ? 'Resume' : 'Play'}
            </button>
          </section>
        )}
      </Show>
      <Show when={activity.rows.some(unfinished)}>
        <section class="section" aria-labelledby="keep-watching">
          <h2 id="keep-watching">Keep watching</h2>
          <ActivityRows only={unfinished} />
        </section>
      </Show>
      <Rail name="Films" kind="film" />
      <Rail name="Episodes" kind="episode" />
    </div>
  )
}

function Rail(props: { name: string; kind: 'film' | 'episode' }): JSX.Element {
  const list = () => titles.list.filter((title) => title.kind === props.kind)
  return (
    <Show when={list().length > 0}>
      <section class="section" aria-label={props.name}>
        <h2>{props.name}</h2>
        <div class="rail">
          <For each={list()}>{(title) => <TitleCard title={title} />}</For>
        </div>
      </section>
    </Show>
  )
}

export function Empty(): JSX.Element {
  return (
    <Show when={titles.loaded}>
      <div class="card">
        <h1>Nothing here yet</h1>
        <p class="dim">
          {capabilities()?.streaming.available
            ? 'Films and shows appear here once your media server has some.'
            : 'This Strimi is not connected to a media server yet.'}
        </p>
      </div>
    </Show>
  )
}
