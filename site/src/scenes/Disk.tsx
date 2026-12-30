import { useState } from 'preact/hooks'
import type { Title } from './films.ts'
import { Icon, Poster, useStory } from './parts.tsx'
import type { IconName } from './parts.tsx'

/** `turn` is the order cleanup goes in, as in crates/strimi-acquire/src/retention.rs. Without one, a title is never touched. */
interface Item { title: Title; size: number; why: string; turn?: number; icon?: IconName }
const TOTAL = 2000
const FULL = 0.84
const [HIGH, LOW] = [0.8, 0.7]
const ITEMS: Item[] = [
  { title: 'Winter Frequency', size: 88, why: 'Playing now', icon: 'play' },
  { title: 'Harbour Lights', size: 58, why: 'A favorite', icon: 'heart' },
  { title: 'Night Ferry', size: 96, why: 'Season finished 3 weeks ago', turn: 1 },
  { title: 'Copper Weather', size: 71, why: 'Here a month, nobody started it', turn: 2 },
  { title: 'Paper Satellites', size: 62, why: 'Finished 2 months ago', turn: 3 },
  { title: 'A Map of Tuesday', size: 52, why: 'Finished 6 weeks ago', turn: 4 },
  { title: 'The Long Orchard', size: 66, why: 'Finished a month ago', turn: 5 },
]

/** What goes, in order, until the disk is down to the low line or nothing else may go. */
function plan(kept: ReadonlySet<Title>): Title[] {
  const gone: Title[] = []
  let used = FULL * TOTAL
  for (const item of ITEMS.filter((one) => one.turn && !kept.has(one.title)).sort((a, b) => (a.turn ?? 0) - (b.turn ?? 0))) {
    if (used <= LOW * TOTAL) break
    gone.push(item.title)
    used -= item.size
  }
  return gone
}

export function Disk() {
  const [kept, setKept] = useState<ReadonlySet<Title>>(new Set(['Paper Satellites']))
  const [cleaned, setCleaned] = useState(true)
  const story = useStory([[1800, () => setCleaned(true)]], () => setCleaned(false))
  const gone = cleaned ? plan(kept) : []
  const freed = ITEMS.filter((item) => gone.includes(item.title)).reduce((sum, item) => sum + item.size, 0)
  const used = FULL - freed / TOTAL
  const keep = (title: Title): void => {
    const next = new Set(kept)
    if (!next.delete(title)) next.add(title)
    setKept(next)
    setCleaned(false)
  }
  return (
    <div class="disk" data-scene="disk" {...story.bind}>
      <div class="gauge">
        <p><b>{Math.round(used * 100)}%</b> of the disk is in use</p>
        <div class="bar" aria-hidden="true">
          <i style={{ '--done': used }} data-over={used > HIGH || undefined} />
          <span style={{ '--at': LOW }}>70</span><span style={{ '--at': HIGH }}>80</span>
        </div>
      </div>
      <ul class="shelf">
        {ITEMS.map((item) => {
          const [isGone, isKept] = [gone.includes(item.title), kept.has(item.title)]
          return (
            <li key={item.title} data-gone={isGone || undefined}>
              <Poster of={item.title} />
              <span><b>{item.title}</b><small>{isGone ? 'Removed' : isKept ? 'Pinned by you' : item.why}</small></span>
              <em>{item.size} GB</em>
              {item.icon
                ? <span class="safe" title={item.why}><Icon name={item.icon} /></span>
                : <button type="button" class="pin" aria-pressed={isKept} aria-label={`Keep ${item.title}`} onClick={() => keep(item.title)}><Icon name="pin" /></button>}
            </li>
          )
        })}
      </ul>
      <div class="disk-foot">
        <button class="button primary" type="button" onClick={() => setCleaned(!cleaned)}><Icon name={cleaned ? 'again' : 'bin'} />{cleaned ? 'Put it back' : 'Clean up'}</button>
        <p role="status">{!cleaned ? 'Pin what you want to keep. Then clean up.' : used <= LOW ? `${freed} GB freed. It stopped at ${Math.round(used * 100)}%.` : `${freed} GB freed. Nothing else is safe to remove.`}</p>
      </div>
    </div>
  )
}
