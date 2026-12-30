import { useState } from 'preact/hooks'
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

const Command = ({ text, name, exact }: { text: string; name: string; exact?: boolean }) => (
  <div class="command">
    <pre tabIndex={exact ? 0 : undefined} role={exact ? 'group' : undefined} aria-label={exact ? name : undefined}><code>{text}</code></pre>
    <Copy text={text} what="Copy" />
  </div>
)

const VIEWS = [['self', 'Do it yourself'], ['agent', 'Hand it to an agent']] as const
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
            <h3>Make a folder</h3>
            <p>This gets the settings for Caddy, which handles HTTPS and sends the video. Then put an API key from your media server after <code>MEDIA_KEY=</code> in <code>.env</code>.</p>
            <Command name="Make a folder" text={FETCH} />
          </li>
          <li>
            <h3>Save this as <code>compose.yaml</code></h3>
            <p>Use your own address in place of <code>watch.example.com</code>, and your media server in place of <code>192.168.1.20:8096</code>.</p>
            <Command name="compose.yaml" text={COMPOSE} exact />
          </li>
          <li>
            <h3>Start it and sign in</h3>
            <p>The code works once, for 15 minutes. The first one makes you the owner. <a href="/install.md#find-your-user-id">Find your user ID</a></p>
            <Command name="Start Strimi" text={OWNER} />
          </li>
        </ol>
        <p class="more">Connecting TVs, requests, disk cleanup and backups are in <a href="/install.md">the full steps</a>.</p>
      </div>
      <div role="tabpanel" id="panel-agent" aria-labelledby="tab-agent" hidden={view !== 'agent'}>
        <p>Paste this into the coding agent on your server.</p>
        <blockquote>{PROMPT}</blockquote>
        <Copy text={PROMPT} what="Copy prompt" primary />
        <p class="more">It follows <a href="/install.md">these steps</a>. You can read them first.</p>
      </div>
    </div>
  )
}
