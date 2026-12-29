import { pathTo, quickCode } from '@strimi/core/routes'
import { createMemo, createSignal, For, Match, Show, Switch } from 'solid-js'
import type { JSX } from 'solid-js'
import { Dynamic } from 'solid-js/web'
import { onLinkClick, query } from '../router.ts'
import { Failed, Waiting } from '../ui/cards.tsx'
import { AppLogin, CodeEntry, Copied } from '../ui/connecting.tsx'
import { useApi } from '../ui/data.ts'
import { Dialog } from '../ui/dialog.tsx'
import type { DialogHandle } from '../ui/dialog.tsx'
import { platform } from '../ui/guides.ts'
import type { Answered, Check, Guide, Guides, PlayerApp, Step } from '../ui/guides.ts'
import { Next } from '../ui/icons.tsx'
import { copy } from '../ui/share.ts'
import { Back } from '../ui/shell-icons.tsx'
import { GLYPHS, SKETCHES } from '../ui/sketches.tsx'
import { Words } from '../ui/words.tsx'
import '../styles/forms.css'
import '../styles/connect.css'

const HERE = { page: 'connect' } as const

/** A step within this page. Each has an address, so Back goes one screen back. */
function To(props: { to: string; class?: string; children: JSX.Element }): JSX.Element {
  return <a class={props.class} href={pathTo(HERE) + props.to} onClick={(event) => onLinkClick(event, HERE, props.to)}>{props.children}</a>
}

const search = (parts: Record<string, string | undefined>): string => `?${new URLSearchParams(Object.entries(parts).filter((part): part is [string, string] => part[1] !== undefined))}`

export default function Connect(): JSX.Element {
  const guides = useApi<Guides>(() => '/connect/guides')
  const asked = createMemo(() => new URLSearchParams(query()))
  return (
    <Show when={guides.value} fallback={<div class="page narrow"><h1>Connect</h1>{guides.error ? <Failed text={guides.error} retry={guides.refresh} /> : <Waiting shape="rows" count={5} />}</div>}>
      {(all) => (
        <Switch fallback={<Picker all={all()} />}>
          <Match when={quickCode('', query())} keyed>
            {(code) => (
              <section class="page narrow">
                <BackTo to="">All devices</BackTo>
                <h1>Connect this TV</h1>
                <p>Only confirm if this code is on your TV.</p>
                <CodeEntry words={all().code} flow={all().flow} initialCode={code} />
              </section>
            )}
          </Match>
          <Match when={all().finder.checks.find((one) => one.id === asked().get('find'))} keyed>
            {(check) => <Finder check={check} all={all()} from={asked().get('from')} />}
          </Match>
          <Match when={all().guides.find((one) => one.id === asked().get('device'))} keyed>
            {(guide) => <Setup guide={guide} all={all()} after={asked().get('after')} />}
          </Match>
        </Switch>
      )}
    </Show>
  )
}

/** Where to begin: be asked, or say what is there. */
function Picker(props: { all: Guides }): JSX.Element {
  const group = (isTv: boolean) => props.all.guides.filter((guide) => guide.isTv === isTv)
  return (
    <div class="page">
      <header class="connect-head">
        <h1>{props.all.title}</h1>
        <p class="lede">{props.all.lede}</p>
      </header>
      <section class="finder" aria-label={props.all.finder.title}>
        <Dynamic component={SKETCHES['any']} />
        <div>
          <h2>{props.all.finder.title}</h2>
          <p>{props.all.finder.text}</p>
          <To class="button primary" to={search({ find: props.all.finder.checks[0]?.id })}>{props.all.finder.button}</To>
        </div>
      </section>
      <Tiles name="On the TV" guides={group(true)} />
      <Tiles name="On a phone or computer" guides={group(false)} />
      <OnYourPhone />
    </div>
  )
}

function Tiles(props: { name: string; guides: Guide[] }): JSX.Element {
  return (
    <section class="section" aria-label={props.name}>
      <h2>{props.name}</h2>
      <div class="tiles">
        <For each={props.guides}>{(guide) => <To class="tile" to={search({ device: guide.id })}><Dynamic component={GLYPHS[guide.kind] ?? GLYPHS['tv']} /><span>{guide.name}</span></To>}</For>
      </div>
    </section>
  )
}

function OnYourPhone(): JSX.Element {
  let phone!: DialogHandle
  return (
    <section class="section" aria-label="Strimi on your Home Screen">
      <div class="line at-home">
        <span class="what"><h2>Strimi on your Home Screen</h2><span>It opens full screen, like any other app.</span></span>
        <button class="button" type="button" onClick={() => phone.open()}>Show me how</button>
      </div>
      <HomeScreen ref={(handle) => (phone = handle)} />
    </section>
  )
}

function HomeScreen(props: { ref: (handle: DialogHandle) => void }): JSX.Element {
  let dialog!: DialogHandle
  return (
    <Dialog label="Add Strimi to your phone" ref={(handle) => props.ref((dialog = handle))}>
      <ol class="steps">
        <li><p>Open this address in Safari on an iPhone, or Chrome on Android.</p></li>
        <li><p>Tap Share on an iPhone, or the menu in Chrome.</p></li>
        <li><p>Choose Add to Home Screen.</p></li>
      </ol>
      <div class="buttons">
        <button class="button primary" type="button" onClick={() => void copy(`${location.origin}/app`, 'Address copied')}>Copy address</button>
        <button class="button" type="button" onClick={() => dialog.close()}>Done</button>
      </div>
    </Dialog>
  )
}

const BackTo = (props: { to: string; children: string }): JSX.Element => <To class="back-to" to={props.to}><Back />{props.children}</To>

/** One question about the TV in front of somebody, with pictures to compare it with. */
function Finder(props: { check: Check; all: Guides; from: string | null }): JSX.Element {
  const hasSketches = () => props.check.answers.some((answer) => SKETCHES[answer.id])
  const target = (answer: Answered): string => (answer.check ? search({ find: answer.check }) : search({ device: answer.guide, after: answer.id }))
  const before = (): string => {
    if (props.from) return search({ device: props.from })
    return props.check.back ? search({ find: props.check.back }) : ''
  }
  const kindOf = (answer: Answered) => GLYPHS[props.all.guides.find((guide) => guide.id === answer.guide)?.kind ?? 'tv']
  return (
    <div class="page" classList={{ narrow: !hasSketches() }}>
      <header class="connect-head">
        <BackTo to={before()}>{before() ? 'Back' : 'All devices'}</BackTo>
        <Show when={props.check.step}><p class="step-of">{props.check.step}</p></Show>
        <h1>{props.check.title}</h1>
        <p class="lede"><Words text={props.check.lede} /></p>
      </header>
      <Show when={SKETCHES[props.check.id]}>{(sketch) => <Dynamic component={sketch()} />}</Show>
      <div class={hasSketches() ? 'screens' : 'answers'}>
        <For each={props.check.answers}>
          {(answer) => (
            <To class="answer" to={target(answer)}>
              <Show when={hasSketches()} fallback={<Show when={props.check.id === 'stick'}><Dynamic component={kindOf(answer)} /></Show>}><Dynamic component={SKETCHES[answer.id]} /></Show>
              <span class="what"><b>{answer.name}</b><Show when={answer.cue}><span>{answer.cue}</span></Show></span>
              <Show when={!hasSketches()}><Next /></Show>
            </To>
          )}
        </For>
      </div>
      <Show when={props.check.hint}>{(hint) => <p class="dim">{hint()}</p>}</Show>
      <Show when={props.check.tips}>
        {(tips) => (
          <section class="section tips" aria-label={tips().title}>
            <h2>{tips().title}</h2>
            <ul><For each={tips().items}>{(item) => <li><Words text={item} /></li>}</For></ul>
          </section>
        )}
      </Show>
    </div>
  )
}

/** Everything one device needs, from the store to the code on its screen. */
function Setup(props: { guide: Guide; all: Guides; after: string | null }): JSX.Element {
  const [chosen, setChosen] = createSignal(props.guide.apps[0]?.id)
  const app = () => props.guide.apps.find((one) => one.id === chosen()) ?? props.guide.apps[0]
  const answered = () => props.all.finder.checks.flatMap((check) => check.answers.map((answer) => ({ ...answer, from: check.id }))).find((answer) => answer.id === props.after)
  const notes = () => props.guide.notes?.filter((note) => note.after === (props.after ?? props.guide.id)) ?? []
  return (
    <div class="page narrow">
      <header class="connect-head">
        <BackTo to={answered() ? search({ find: answered()?.from }) : ''}>{answered() ? 'Back' : 'All devices'}</BackTo>
        <h1>{answered()?.title ?? props.guide.title}</h1>
        <For each={notes()}>
          {(note) => <p><Words text={note.text} /> <Show when={note.choice}>{(choice) => <To class="link" to={search({ find: choice().to, from: choice().back })}>{choice().text}</To>}</Show></p>}
        </For>
      </header>
      <Show when={props.guide.apps.length > 1}>
        <fieldset class="apps">
          <legend>Pick one app</legend>
          <For each={props.guide.apps}>
            {(one) => (
              <label class="app">
                <input type="radio" name="app" value={one.id} checked={chosen() === one.id} onChange={() => setChosen(one.id)} />
                <span class="what">
                  <b>{one.name}</b>
                  <span class="tags">{one.tags.join(' · ')}</span>
                  <span>{one.why}</span>
                </span>
              </label>
            )}
          </For>
        </fieldset>
      </Show>
      <Show when={app()} keyed>{(one) => <AppSteps app={one} all={props.all} />}</Show>
      <Show when={props.guide.tip}>{(tip) => <p><Words text={tip()} /></p>}</Show>
      <Show when={props.guide.more}>
        {(more) => (
          <details class="fold">
            <summary>Other apps</summary>
            <div>
              <p class="dim">{more().text}</p>
              <For each={more().links}>{(link) => <p><Outside {...link} /><span class="dim"> {link.text}</span></p>}</For>
            </div>
          </details>
        )}
      </Show>
      <Show when={props.guide.escape}>
        {(escape) => <p class="dim escape">{escape().text} <To class="link" to={search({ find: escape().to, from: props.guide.id })}>{escape().link}</To></p>}
      </Show>
    </div>
  )
}

const Outside = (props: { name: string; url: string }): JSX.Element => <a class="link" href={props.url} target="_blank" rel="noopener noreferrer">{props.name}</a>

function AppSteps(props: { app: PlayerApp; all: Guides }): JSX.Element {
  let phone!: DialogHandle
  const isHere = () => props.app.browser?.on === platform()
  // Older guides use the previous labels for the two browser actions.
  const steps = () => props.app.browser ? props.app.steps.map((step) => ({
    ...step, text: step.text.replace('**Watch in Browser**, or **Watch Now**', '**Watch** or **Resume**'),
  })) : props.app.steps
  return (
    <>
      <Show when={isHere() && props.app.browser} fallback={<Steps steps={steps()} all={props.all} />}>
        {(browser) => (
          <section class="panel-box">
            <h2>{browser().title}</h2>
            <p>{browser().text}</p>
            <Show when={browser().canInstall}><div class="buttons"><button class="button primary" type="button" onClick={() => phone.open()}>Show me how</button></div></Show>
            <HomeScreen ref={(handle) => (phone = handle)} />
          </section>
        )}
      </Show>
      <Show when={props.app.fallback}>
        {(other) => <details class="fold"><summary>{other().title}</summary><div><Steps steps={other().steps} all={props.all} /></div></details>}
      </Show>
      <Show when={props.app.codeInstead}>
        <details class="fold"><summary>My app shows a 6-digit code</summary><div><CodeEntry words={props.all.code} flow={props.all.flow} /></div></details>
      </Show>
    </>
  )
}

function Steps(props: { steps: Step[]; all: Guides }): JSX.Element {
  return (
    <ol class="steps">
      <For each={props.steps}>
        {(step) => (
          <li>
            <p><Words text={step.text} /></p>
            <Show when={step.link}>{(link) => <p><Outside {...link()} /></p>}</Show>
            <Show when={step.address && step.slot !== 'login'}><dl class="login"><Copied name="Address" value={step.address ?? ''} /></dl></Show>
            <Show when={step.screen}>
              {(screen) => (
                <div class="tv-screen" aria-hidden="true">
                  <For each={screen().fields}>{(field) => <span>{field}</span>}</For>
                  <b>{screen().select}</b>
                </div>
              )}
            </Show>
            <Show when={step.callout}>{(words) => <p class="callout"><Words text={words()} /></p>}</Show>
            <For each={step.notes}>{(note) => <p class="small dim"><Words text={note} /></p>}</For>
            <Show when={step.choice}>{(choice) => <p><To class="link small" to={search({ find: choice().to, from: choice().back })}>{choice().text}</To></p>}</Show>
            <Show when={step.slot === 'code'}><CodeEntry words={props.all.code} flow={props.all.flow} /></Show>
            <Show when={step.slot === 'login'}><AppLogin words={props.all.appLogin} /></Show>
          </li>
        )}
      </For>
    </ol>
  )
}
