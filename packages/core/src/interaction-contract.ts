/** How the shell and the player behave. The app runs on this, and so do its tests. */

export const SHELL = {
  /** The tab bar's bottom edge and the visible bottom edge are the same line. */
  tabBarDetachmentPx: 0,
  horizontalOverflowPx: 0,
  /** Left alone at each side, so the phone's back swipe never meets a control. */
  edgeGutterPx: 20,
  /** Smaller text makes iOS zoom the page when an input gets focus. */
  smallestInputPx: 16,
  /** A visible area this much shorter than the window means a keyboard is open. */
  keyboardMinPx: 120,
} as const

/** These elements are made once and stay the same objects for the page's life. */
export const PERMANENT_ELEMENTS = ['video', 'canvas'] as const

/** Toasts live in the browser's top layer, above any open dialog. One that offers something stays longer. */
export const TOASTS = { popover: 'manual', visibleMs: 4_000, withActionMs: 9_000, atOnce: 3 } as const

export interface Viewport {
  innerHeight: number
  visibleHeight: number
  /** Pinch zoom shrinks the visible height too, and is not a keyboard. */
  scale: number
}

export function shellLayout({ innerHeight, visibleHeight, scale }: Viewport): { height: number; keyboard: boolean } {
  if (scale > 1.01) return { height: innerHeight, keyboard: false }
  const keyboard = innerHeight - visibleHeight >= SHELL.keyboardMinPx
  return { height: Math.round(keyboard ? visibleHeight : innerHeight), keyboard }
}

export interface Size {
  width: number
  height: number
}

export interface Rect extends Size {
  x: number
  y: number
}

const WIDESCREEN: Size = { width: 16, height: 9 }

/** Where the picture is inside its box. The rest of the box is black bars. */
export function fitPicture(box: Size, video: Size): Rect {
  const shape = video.width > 0 && video.height > 0 ? video : WIDESCREEN
  const scale = Math.min(box.width / shape.width, box.height / shape.height)
  const width = shape.width * scale
  const height = shape.height * scale
  return { x: (box.width - width) / 2, y: (box.height - height) / 2, width, height }
}

/** The scrub bar and the buttons under it, up from the bottom of the player. */
export const CONTROLS_PX = 112

/**
 * The part of the picture that captions keep to. While the controls show, that
 * is under the buttons in the middle and over the bar at the bottom, which is
 * never taken to need more than the lowest third of the picture.
 */
export function captionRoom({ picture, stageHeight, controlsShown, middleEndsAt }: {
  picture: Rect
  stageHeight: number
  controlsShown: boolean
  /** The bottom edge of the buttons in the middle, down from the top of the player. */
  middleEndsAt: number
}): { above: number; below: number } {
  if (!controlsShown) return { above: 0, below: 0 }
  const third = picture.height / 3
  const underPicture = stageHeight - picture.y - picture.height
  return {
    above: Math.min(2 * third, Math.max(0, middleEndsAt - picture.y)),
    below: Math.min(third, Math.max(0, CONTROLS_PX - underPicture)),
  }
}

export const GESTURES = {
  holdMs: 380,
  doubleTapMs: 280,
  /** Moving this far means a scroll or a swipe, not a press. */
  slopPx: 10,
  seekMs: 10_000,
  holdRate: 2,
} as const

export type GestureAction =
  | { type: 'toggle-controls' }
  | { type: 'seek'; byMs: number }
  | { type: 'hold-start'; rate: number }
  | { type: 'hold-end' }

export interface GestureState {
  readonly press: { x: number; y: number; at: number } | undefined
  readonly holding: boolean
  readonly lastTap: { side: Side; at: number } | undefined
}

export type GestureEvent =
  | { type: 'down'; x: number; y: number; width: number }
  | { type: 'move'; x: number; y: number }
  | { type: 'up'; width: number }
  | { type: 'cancel' }
  /** Sent when `holdMs` has passed since `down`. */
  | { type: 'timer' }

/** Left, middle and right: the way a double tap there seeks. */
type Side = -1 | 0 | 1

export const GESTURE_IDLE: GestureState = { press: undefined, holding: false, lastTap: undefined }

/**
 * One tap shows or hides the controls at once. A second tap in the same outer
 * third seeks instead, and puts the controls back as they were.
 */
export function stepGesture(
  state: GestureState,
  event: GestureEvent,
  now: number,
): { state: GestureState; actions: GestureAction[] } {
  const { press } = state
  switch (event.type) {
    case 'down': {
      const inGutter = event.x < SHELL.edgeGutterPx || event.x > event.width - SHELL.edgeGutterPx
      if (inGutter || press) return { state, actions: [] }
      return { state: { ...state, press: { x: event.x, y: event.y, at: now } }, actions: [] }
    }
    case 'timer':
      if (!press || state.holding || now - press.at < GESTURES.holdMs) return { state, actions: [] }
      return {
        state: { press, holding: true, lastTap: undefined },
        actions: [{ type: 'hold-start', rate: GESTURES.holdRate }],
      }
    case 'move': {
      if (!press || state.holding) return { state, actions: [] }
      const moved = Math.hypot(event.x - press.x, event.y - press.y) > GESTURES.slopPx
      return { state: moved ? GESTURE_IDLE : state, actions: [] }
    }
    case 'cancel':
      return { state: GESTURE_IDLE, actions: state.holding ? [{ type: 'hold-end' }] : [] }
    case 'up': {
      if (!press) return { state, actions: [] }
      if (state.holding) return { state: GESTURE_IDLE, actions: [{ type: 'hold-end' }] }
      const side = sideOf(press.x, event.width)
      const again = state.lastTap?.side === side && now - state.lastTap.at <= GESTURES.doubleTapMs
      if (side === 0 || !again) {
        return { state: { ...GESTURE_IDLE, lastTap: { side, at: now } }, actions: [{ type: 'toggle-controls' }] }
      }
      return {
        state: GESTURE_IDLE,
        actions: [
          { type: 'toggle-controls' },
          { type: 'seek', byMs: side * GESTURES.seekMs },
        ],
      }
    }
  }
}

function sideOf(x: number, width: number): Side {
  if (x < width / 3) return -1
  return x > (width * 2) / 3 ? 1 : 0
}

export interface Trickplay {
  width: number
  height: number
  columns: number
  rows: number
  count: number
  intervalMs: number
  urls: string[]
}

export interface TrickplayFrame {
  url: string
  x: number
  y: number
}

/** Which picture shows `ms`, and where it is on its sheet. */
export function trickplayFrame(sheet: Trickplay, ms: number): TrickplayFrame | undefined {
  const frame = Math.min(sheet.count - 1, Math.max(0, Math.floor(ms / sheet.intervalMs)))
  const perSheet = sheet.columns * sheet.rows
  const url = sheet.urls[Math.floor(frame / perSheet)]
  if (url === undefined) return undefined
  const cell = frame % perSheet
  return { url, x: (cell % sheet.columns) * sheet.width, y: Math.floor(cell / sheet.columns) * sheet.height }
}

export interface Marker {
  kind: string
  startMs: number
  endMs: number
}

const SKIPPABLE: Record<string, string> = { intro: 'Skip intro', recap: 'Skip recap', outro: 'Skip credits' }

/** The skip button to show now. It leaves a second early, when it is no use. */
export function skipAt(markers: readonly Marker[], ms: number, reserved?: Marker): { label: string; toMs: number } | undefined {
  const marker = markers.find((one) => one !== reserved && Object.hasOwn(SKIPPABLE, one.kind) && ms >= one.startMs && ms < one.endMs - 1_000)
  return marker && { label: SKIPPABLE[marker.kind] as string, toMs: marker.endMs }
}

/**
 * The order for a live update. Rows already on screen stay where they are, so
 * nothing moves under a finger and a focused button is never taken out and put
 * back. New rows go on top.
 */
export function keepOrder<T extends { key: string }>(shown: readonly { key: string }[], next: readonly T[]): T[] {
  const byKey = new Map(next.map((row) => [row.key, row]))
  const kept = shown.flatMap(({ key }) => byKey.get(key) ?? [])
  const known = new Set(kept.map((row) => row.key))
  return [...next.filter((row) => !known.has(row.key)), ...kept]
}
