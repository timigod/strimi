import { pathTo } from '@strimi/core/routes'
import { lazy, Match, Show, Suspense, Switch } from 'solid-js'
import type { JSX } from 'solid-js'
import { onLinkClick, query, setSearch } from '../router.ts'
import { capabilities, user } from '../store.ts'
import { Tabs } from '../ui/cards.tsx'
import '../styles/forms.css'
import '../styles/you.css'

const Diary = lazy(() => import('./you-diary.tsx'))
const Devices = lazy(() => import('./you-devices.tsx'))
const Settings = lazy(() => import('./you-settings.tsx'))

type View = 'diary' | 'devices' | 'settings'

export default function You(): JSX.Element {
  const views = () => ([['diary', 'Diary'], ['devices', 'Devices'], ['settings', 'Settings']] as const satisfies (readonly [View, string])[])
    .filter(([name]) => name !== 'diary' || capabilities()?.diary.available)
  const view = (): View => {
    const asked = new URLSearchParams(query()).get('tab')
    return views().find(([name]) => name === asked)?.[0] ?? views()[0]?.[0] ?? 'settings'
  }
  // An owner who is still alone needs this the most: it is where the first friend is invited.
  const runs = () => user()?.isOwner || user()?.isAdmin
  return (
    <div class="page narrow">
      <header class="you-head">
        <h1>{user()?.name}</h1>
        <Show when={runs()}><a class="button" href={pathTo({ page: 'manage' })} onClick={(event) => onLinkClick(event, { page: 'manage' })}>Friends</a></Show>
      </header>
      <Tabs label="What to show" tabs={views()} value={view()} onChange={(next) => setSearch(`?tab=${next}`)} />
      <Suspense><Switch>
        <Match when={view() === 'diary'}><Diary /></Match>
        <Match when={view() === 'devices'}><Devices /></Match>
        <Match when={view() === 'settings'}><Settings /></Match>
      </Switch></Suspense>
    </div>
  )
}
