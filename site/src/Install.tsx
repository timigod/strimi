import { useEffect, useRef, useState } from 'preact/hooks'
import { SITE } from './config.ts'

export const PROMPT = `Read ${SITE}/install.md and set up Strimi for me. Ask where my media server is, which address people will use, and whether Strimi should also handle requests and disk cleanup. Then install it, check that it works, and give me my sign-in code.`

async function put(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text)
  } catch {
    // Older browsers, and pages opened without HTTPS.
    const box = Object.assign(document.createElement('textarea'), { value: text })
    document.body.append(box)
    box.select()
    document.execCommand('copy')
    box.remove()
  }
}

function Copy({ text, what, primary = false }: { text: string; what: string; primary?: boolean }) {
  const [copied, setCopied] = useState(false)
  const copy = async (): Promise<void> => {
    await put(text)
    setCopied(true)
    setTimeout(() => setCopied(false), 2000)
  }
  return (
    <button type="button" class={`button copy${primary ? ' primary' : ''}`} onClick={() => void copy()}>
      {/* Both words keep their room, so the button never changes size. */}
      <span data-on={!copied || undefined} aria-hidden={copied}>{what}</span>
      <span data-on={copied || undefined} aria-hidden={!copied}>Copied</span>
    </button>
  )
}

function Command({ text, name }: { text: string; name: string }) {
  const pre = useRef<HTMLPreElement>(null)
  const [more, setMore] = useState(false)
  const look = (): void => {
    const element = pre.current
    if (element) setMore(element.scrollLeft + element.clientWidth < element.scrollWidth - 2)
  }
  useEffect(() => {
    const watcher = new ResizeObserver(look)
    if (pre.current) watcher.observe(pre.current)
    return () => watcher.disconnect()
  }, [])
  return (
    <div class="command" data-more={more || undefined}>
      <pre ref={pre} tabIndex={0} role="group" aria-label={name} onScroll={look}><code>{text}</code></pre>
      <Copy text={text} what="Copy" />
    </div>
  )
}

const VIEWS = [['self', 'Manual setup'], ['agent', 'Use a coding agent']] as const
type View = (typeof VIEWS)[number][0]

export function Install() {
  const [view, setView] = useState<View>('self')
  const move = (event: KeyboardEvent): void => {
    if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return
    const next = view === 'agent' ? 'self' : 'agent'
    setView(next)
    document.getElementById(`tab-${next}`)?.focus()
  }
  return (
    <div class="install">
      <div class="choice" role="tablist" aria-label="How to install" onKeyDown={move}>
        {VIEWS.map(([id, name]) => (
          <button key={id} type="button" role="tab" id={`tab-${id}`} aria-controls={`panel-${id}`} aria-selected={view === id} tabIndex={view === id ? 0 : -1} onClick={() => setView(id)}>{name}</button>
        ))}
      </div>
      <div role="tabpanel" id="panel-self" aria-labelledby="tab-self" hidden={view !== 'self'}>
        <ol class="steps">
          <li>
            <h3>Download the config files</h3>
            <p>Start in a fresh folder. Save <code>compose.yaml</code> beside <code>caddy/Caddyfile</code>. Docker creates the private <code>strimi-data</code> volume at <code>/data</code> for the image user <code>65532:65532</code>.</p>
            <Command name="Download config files" text={__SETUP__.download} />
          </li>
          <li>
            <h3>Create a private settings file</h3>
            <p>Run this once, then edit <code>.env</code>. Set both URLs and replace <code>REPLACE_ME</code> with a Jellyfin server key from <strong>Dashboard</strong>, then <strong>API Keys</strong>. Keep the generated gate secret private.</p>
            <Command name="Create settings" text={__SETUP__.settings} />
          </li>
          <li>
            <h3>Start Strimi and create the owner account</h3>
            <p>Replace <code>USER_ID</code> with your Jellyfin user ID. <a href="/install#find-your-user-id">Find your user ID</a></p>
            <p>Open your public address, choose <strong>Use a code instead</strong>, and enter the code. It works once and expires after 15 minutes. The first code creates the owner account. Add a passkey under <strong>You</strong>, then <strong>Devices</strong>.</p>
            <Command name="Start Strimi" text={__SETUP__.owner} />
          </li>
        </ol>
        <p class="more">The <a href="/install">full installation guide</a> covers TV connections, requests, disk cleanup, backups, and restores.</p>
      </div>
      <div role="tabpanel" id="panel-agent" aria-labelledby="tab-agent" hidden={view !== 'agent'}>
        <p>Paste this prompt into a coding agent that has access to your server.</p>
        <blockquote>{PROMPT}</blockquote>
        <Copy text={PROMPT} what="Copy prompt" primary />
        <p class="more">The agent will follow the <a href="/install">full installation guide</a> and ask for any details it needs.</p>
      </div>
    </div>
  )
}
