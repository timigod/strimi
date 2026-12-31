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

function Copy({ text, what }: { text: string; what: string }) {
  const [copied, setCopied] = useState(false)
  const copy = async (): Promise<void> => {
    await put(text)
    setCopied(true)
    setTimeout(() => setCopied(false), 2000)
  }
  return (
    <button type="button" class="button copy" onClick={() => void copy()}>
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

const VIEWS = [['agent', 'With a coding agent'], ['self', 'By hand']] as const
type View = (typeof VIEWS)[number][0]

/** Two ways through the same Docker Compose setup: an agent follows the guide, or you run its three commands. */
export function Install() {
  const [view, setView] = useState<View>('agent')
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
      <div role="tabpanel" id="panel-agent" aria-labelledby="tab-agent" hidden={view !== 'agent'}>
        <p>Paste this into a coding agent on your server.</p>
        <div class="command prompt">
          <blockquote>{PROMPT}</blockquote>
          <Copy text={PROMPT} what="Copy prompt" />
        </div>
      </div>
      <div role="tabpanel" id="panel-self" aria-labelledby="tab-self" hidden={view !== 'self'}>
        <ol class="steps">
          <li>
            <h3>Download the config files</h3>
            <p>Start in a fresh folder, with curl, OpenSSL, and ports 80 and 443 open.</p>
            <Command name="Download config files" text={__SETUP__.download} />
          </li>
          <li>
            <h3>Create a private settings file</h3>
            <p>Then edit <code>.env</code>. Set both addresses and replace <code>REPLACE_ME</code> with a key from <strong>Dashboard</strong>, <strong>API Keys</strong> in Jellyfin.</p>
            <Command name="Create settings" text={__SETUP__.settings} />
          </li>
          <li>
            <h3>Start Strimi and create the owner account</h3>
            <p>Replace <code>USER_ID</code> with <a href="/install#find-your-user-id">your Jellyfin user ID</a>.</p>
            <Command name="Start Strimi" text={__SETUP__.owner} />
            <p>Open your address, choose <strong>Use a code instead</strong>, and enter the code within 15 minutes.</p>
          </li>
        </ol>
      </div>
    </div>
  )
}
