import { useEffect, useRef, useState } from 'preact/hooks'
import { IMAGE, REPO, SITE } from './config.ts'

export const PROMPT = `Read ${SITE}/install.md and set up Strimi for me. Ask where my media server is, which address people will use, and whether Strimi should also handle requests and disk cleanup. Then install it, check that it works, and give me my sign-in code.`

const FETCH = `mkdir -p strimi/data && cd strimi
curl -fsSLO ${REPO}/raw/main/deploy/caddy/Caddyfile
printf 'MEDIA_KEY=\\nGATE_SECRET=%s\\n' "$(openssl rand -hex 32)" > .env
chmod 600 .env`
const COMPOSE = `services:
  strimi:
    image: ${IMAGE}:latest
    user: "1000:1000"
    environment:
      STRIMI_PUBLIC_URL: https://watch.example.com
      STRIMI_MEDIA_UPSTREAM_URL: http://192.168.1.20:8096
      STRIMI_MEDIA_UPSTREAM_TOKEN: \${MEDIA_KEY:?}
      STRIMI_GATE_SECRET: \${GATE_SECRET:?}
      STRIMI_REQUIRE_VIEWER_BINDING: "1"
    volumes: ["./data:/data"]
    restart: unless-stopped
  caddy:
    image: caddy:2
    environment:
      STRIMI_SITE: watch.example.com
      STRIMI_APP: strimi:8640
      STRIMI_MEDIA: 192.168.1.20:8096
      STRIMI_GATE_SECRET: \${GATE_SECRET:?}
    ports: ["80:80", "443:443"]
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - caddy:/data
    restart: unless-stopped
volumes:
  caddy:`
const OWNER = `docker compose up -d
docker compose exec strimi /usr/local/bin/strimi-server \\
  sign-in-code "Your name" --upstream-user YOUR_USER_ID`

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

/** `exact` text is laid out by its spaces, so its lines never break. On a phone none of them do. */
function Command({ text, name, exact }: { text: string; name: string; exact?: boolean }) {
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
    <div class="command" data-exact={exact || undefined} data-more={more || undefined}>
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
            <h3>Create the config files</h3>
            <p>Download the Caddyfile and create a private <code>.env</code> file. Caddy handles HTTPS and authorizes media requests. Add your media server API key after <code>MEDIA_KEY=</code> in <code>.env</code>.</p>
            <Command name="Create config files" text={FETCH} />
          </li>
          <li>
            <h3>Create <code>compose.yaml</code></h3>
            <p>Replace both instances of <code>watch.example.com</code> with your public host name and both instances of <code>192.168.1.20:8096</code> with your media server address.</p>
            <Command name="compose.yaml" text={COMPOSE} exact />
          </li>
          <li>
            <h3>Start Strimi and create the owner account</h3>
            <p>Replace <code>YOUR_USER_ID</code> with your media server user ID. The first sign-in code creates the owner account. It works once and expires after 15 minutes. <a href="/install.md#find-your-user-id">Find your user ID</a></p>
            <Command name="Start Strimi" text={OWNER} />
          </li>
        </ol>
        <p class="more">The <a href="/install.md">full installation guide</a> covers TV connections, requests, disk cleanup, backups, and restores.</p>
      </div>
      <div role="tabpanel" id="panel-agent" aria-labelledby="tab-agent" hidden={view !== 'agent'}>
        <p>Paste this prompt into a coding agent that has access to your server.</p>
        <blockquote>{PROMPT}</blockquote>
        <Copy text={PROMPT} what="Copy prompt" primary />
        <p class="more">The agent will follow the <a href="/install.md">full installation guide</a> and ask for any details it needs.</p>
      </div>
    </div>
  )
}
