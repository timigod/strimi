/** Setting up a TV, as the server tells it. Every name and address in here is its own. */
export interface Choice { text: string; to: string; back?: string }

export interface Step {
  text: string
  notes?: string[]
  address?: string
  slot?: 'code' | 'login'
  link?: { name: string; url: string }
  choice?: Choice
  callout?: string
  screen?: { fields: string[]; select: string }
}

export interface PlayerApp {
  id: string
  name: string
  tags: string[]
  why: string
  steps: Step[]
  fallback?: { title: string; steps: Step[] }
  codeInstead?: boolean
  browser?: { on: Platform; title: string; text: string; canInstall: boolean }
}

export interface Guide {
  id: string
  name: string
  title: string
  kind: string
  isTv: boolean
  escape?: { text: string; link: string; to: string }
  notes?: { after: string; text: string; choice?: Choice }[]
  apps: PlayerApp[]
  tip?: string
  more?: { text: string; links: { name: string; url: string; text: string }[] }
}

export interface Answered { id: string; guide?: string; check?: string; title: string; name: string; cue: string }
export interface Check { id: string; step?: string; title: string; lede: string; back?: string; answers: Answered[]; hint?: string; tips?: { title: string; items: string[] } }

export interface Guides {
  title: string
  lede: string
  finder: { title: string; text: string; button: string; checks: Check[] }
  guides: Guide[]
  code: { label: string; button: string }
  appLogin: { title: string; entry: string; text: string; warning: string; button: string; tip: string; reset: string }
  flow: { title: string; text: string }[]
  address: string
}

export type Platform = 'ios' | 'android' | 'desktop'
export function platform(): Platform {
  // An iPad says it is a Mac, and only its touch screen gives it away.
  if (/iPhone|iPad/.test(navigator.userAgent) || (/Macintosh/.test(navigator.userAgent) && navigator.maxTouchPoints > 1)) return 'ios'
  return /Android/.test(navigator.userAgent) ? 'android' : 'desktop'
}
