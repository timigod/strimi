/** What home screens look like from the sofa. Amber always marks the thing to look for. */
import { For } from 'solid-js'
import type { Component, JSX } from 'solid-js'
import { icon } from './shell-icons.tsx'

interface Box { x: number; y: number; w: number; h: number; kind?: string; r?: number }
const Block = (props: Box): JSX.Element => <rect class={props.kind ?? 'on'} x={props.x} y={props.y} width={props.w} height={props.h} rx={props.r ?? 2} />
const Row = (props: Omit<Box, 'x'> & { xs: number[] }): JSX.Element => <For each={props.xs}>{(x) => <Block x={x} y={props.y} w={props.w} h={props.h} kind={props.kind ?? 'on'} r={props.r ?? 2} />}</For>
const Word = (props: { x: number; y: number; kind?: string; children: string }): JSX.Element => <text class={props.kind ?? 'tell-fill'} x={props.x} y={props.y}>{props.children}</text>

/** The two store icons people know by colour. */
const Triangle = (props: { x: number; y: number; size: number }): JSX.Element => (
  <g transform={`translate(${props.x} ${props.y}) scale(${props.size / 20})`}>
    <path fill="#4285f4" d="M0 0 10 10 0 20z" /><path fill="#ea4335" d="M0 0 13 7.2 10 10z" /><path fill="#fbbc04" d="M13 7.2 18 10l-5 2.8-3-2.8z" /><path fill="#34a853" d="M10 10l3 2.8L0 20z" />
  </g>
)
const BlueStore = (props: { x: number; y: number; size: number }): JSX.Element => (
  <g transform={`translate(${props.x} ${props.y}) scale(${props.size / 20})`}>
    <rect fill="#1c8df5" width="20" height="20" rx="4.5" /><path stroke="#fff" stroke-width="1.8" stroke-linecap="round" d="M10.8 4.8 6 14.6M9.2 4.8l4.8 9.8M4.6 11.8h10.8" />
  </g>
)
const Screen = (props: { children: JSX.Element }): JSX.Element => (
  <svg class="sketch" viewBox="0 0 128 78" aria-hidden="true">
    <rect class="set" x="1" y="1" width="126" height="70" rx="6" /><path class="set" d="M44 76.5h40" />{props.children}
  </svg>
)

/** The picture beside an answer or a check, by the name the guides give it. */
export const SKETCHES: Record<string, Component> = {
  'find-tv': () => (
    <svg class="sketch large" viewBox="0 0 400 214" aria-hidden="true">
      <rect class="set" x="1" y="1" width="318" height="192" rx="10" /><path class="set" d="M112 206h96" />
      <Word x={24} y={32} kind="quiet-word">Home</Word><Word x={74} y={32} kind="word">Apps</Word><path class="under" d="M74 40h29" /><Row xs={[122, 164, 206]} y={24} w={28} h={7} r={3} />
      <Row xs={[24, 96, 168, 240]} y={56} w={58} h={38} kind="dim" r={6} /><Row xs={[24, 240]} y={112} w={58} h={38} kind="dim" r={6} />
      <rect class="tell" x="96" y="106" width="130" height="72" rx="10" /><Triangle x={147} y={115} size={32} /><Word x={161} y={168} kind="word mid">Google Play Store</Word>
      <rect class="remote" x="342" y="32" width="50" height="160" rx="22" /><circle class="on" cx="367" cy="68" r="14" /><circle class="tell" cx="367" cy="108" r="13" />
      <path class="tell-fill" d="m360.5 108 6.5-6 6.5 6v7h-13z" /><Row xs={[354, 370]} y={134} w={10} h={6} r={3} /><Row xs={[354, 370]} y={150} w={10} h={6} r={3} />
    </svg>
  ),
  any: () => (
    <Screen>
      <Row xs={[10, 26, 42]} y={11} w={12} h={3} /><Row xs={[10, 39, 68, 97]} y={24} w={21} h={21} kind="dim" r={4} /><Triangle x={16.5} y={29} size={11} /><BlueStore x={44} y={29} size={11} />
      <path class="violet" d="M76.3 29h4.4v3.3h3.3v4.4h-3.3V40h-4.4v-3.3H73v-4.4h3.3z" /><path class="ask" d="M104.5 31.5a3.5 3.5 0 1 1 4.8 3.2c-1 .5-1.3 1-1.3 2M108 40v.01" /><Row xs={[10, 39, 68, 97]} y={52} w={21} h={10} r={3} />
    </Screen>
  ),
  'find-samsung': () => (
    <Screen><Block x={7} y={7} w={114} h={36} kind="dim" r={3} /><Block x={8} y={48} w={112} h={17} kind="tell" r={4} /><Word x={13} y={60}>Apps</Word><Row xs={[42, 57, 72, 87, 102]} y={52} w={12} h={9} /></Screen>
  ),
  'find-lg': () => (
    <Screen><Row xs={[8, 66]} y={8} w={54} h={22} kind="dim" r={3} /><Block x={8} y={35} w={62} h={29} kind="tell" r={4} /><Word x={14} y={47.5}>LG Content</Word><Word x={14} y={58}>Store</Word><Row xs={[75, 100]} y={35} w={20} h={29} r={3} /></Screen>
  ),
  'find-roku': () => (
    <Screen>
      <Row xs={[46, 72]} y={11} w={22} h={23} kind="purple" r={3} /><Row xs={[46, 72]} y={39} w={22} h={23} kind="purple" r={3} />
      <Block x={10} y={14} w={26} h={3} /><Block x={10} y={22} w={20} h={3} /><Block x={10} y={30} w={24} h={3} /><Block x={10} y={38} w={18} h={3} /><Block x={10} y={46} w={22} h={3} /><Block x={10} y={54} w={20} h={3} />
      <Block x={6} y={9} w={34} h={53} kind="tell" r={4} /><rect class="remote" x="100" y="14" width="22" height="58" rx="8" /><path class="violet" d="M108.5 24h5v5h5v5h-5v5h-5v-5h-5v-5h5z" /><Row xs={[105, 113]} y={46} w={5} h={4} r={1.5} /><Row xs={[105, 113]} y={54} w={5} h={4} r={1.5} />
    </Screen>
  ),
  'find-fire-tv': () => (
    <Screen><Block x={8} y={8} w={112} h={28} kind="tell" r={4} /><text class="fire" x="64" y="26.5" text-anchor="middle">fire tv</text><Row xs={[31, 43, 55, 67, 79, 91]} y={41} w={6} h={6} r={3} /><Row xs={[10, 47, 84]} y={52} w={34} h={12} r={3} /></Screen>
  ),
  'find-apple-tv': () => (
    <Screen>
      <Row xs={[10, 32, 76, 98]} y={10} w={18} h={18} kind="dim" r={4} /><BlueStore x={54.5} y={10.5} size={17} /><Block x={51} y={7} w={24} h={24} kind="tell" r={6} /><Row xs={[10, 32, 54, 76]} y={38} w={18} h={18} kind="dim" r={4} />
      <rect class="remote" x="90" y="50" width="34" height="19" rx="5" /><Word x={107} y={62.5} kind="word mid">tv</Word>
    </Screen>
  ),
  'find-none': () => <Screen><path class="ask" d="M56 29a8 8 0 1 1 11.5 7.2c-2.5 1.3-3.5 2.8-3.5 5.8M64 49v.01" /></Screen>,
}

/** One for each kind of thing a guide is about. */
export const GLYPHS: Record<string, Component> = {
  box: icon(() => <><rect x="4" y="8" width="16" height="9" rx="2.5" /><path d="M16.5 12.5v.01" stroke-width="2.4" /></>),
  stick: icon(() => <><rect x="2.5" y="8.5" width="14" height="7" rx="2" /><path d="M16.5 10.2h4.5v3.6h-4.5" /></>),
  console: icon(() => <path d="M8 7h8a5 5 0 0 1 5 5v3a2.5 2.5 0 0 1-4.6 1.3L15 14.5H9l-1.4 1.8A2.5 2.5 0 0 1 3 15v-3a5 5 0 0 1 5-5zM8.5 9.6v2.8M7.1 11h2.8M15.5 11v.01" />),
  laptop: icon(() => <><rect x="4.5" y="5" width="15" height="10.5" rx="1.5" /><path d="M2.5 19h19" /></>),
  phone: icon(() => <><rect x="7" y="3" width="10" height="18" rx="2.2" /><path d="M11 18h2" /></>),
  tv: icon(() => <><rect x="3" y="5" width="18" height="12" rx="2" /><path d="M8.5 20.5h7" /></>),
}
