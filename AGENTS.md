# Working on Strimi

`README.md` says what Strimi is, how to run it, and how its parts fit together.
This page is for anybody about to change it.

## Before a change is done

```sh
npm run verify                                            # everything that needs no browser
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run bench                                             # real browsers and a real Caddy
```

Look at the pictures in `bench/out/screenshots` after changing anything people see.
When a check fails, fix the cause. Do not loosen the check to make it pass.

## Rules that hold everywhere

- **Licence.** Strimi is `MIT OR Apache-2.0`. Nothing under GPL, LGPL or AGPL may
  be added, tools and test packages included. `npm run check:licences` checks both
  lock files and the build.
- **Size.** The first visit stays under 25 KiB, gzipped. The player loads later.
- **Privacy.** The media server's address and token never reach a browser. The app
  asks for nothing from any other site.
- **Words.** The app never names the software behind it. Text is short and plain,
  with no em or en dashes.
- **Touch.** Everything that can be tapped is at least 44 px high.

## Decisions belong in `packages/core`

A rule that gives the same answer for the same input goes there, with no browser
and no clock in it. Each file is listed in `semantic/mutation.json` and has to pass
both of these when it changes:

```sh
npm run coverage:task -- <module>    # every line and branch
npm run mutation:task -- <module>    # every mutant caught
```

Code that draws, stores or talks to the network is tested where it runs: the
server in `crates/strimi-server/tests`, and the app in `bench/browser`.

## Commits

One change each, with a message that says what is different and why. Name the
people responsible as authors. Commits carry no credit lines for tools.
`git config core.hooksPath .githooks` turns on the check for that.

## Surfaces parity table

Before shipping a change, record evidence for each affected row. Add a row for
a new surface. Report the wiring, fixture sizes and screens covered by a check
count. Say which walks were skipped and why.

| Surface | Automated Checks | Copy Pass | Real-Device iMac Simulator Walk | Blind 2-Family Panel |
| --- | --- | --- | --- | --- |
| App | Root verification, Rust tests, wire fixtures, native and legacy browser journeys, bundle budget | Read every changed screen and empty or error state | Sign in, search with the keyboard, request, retry, play and resume in Safari and from the Home Screen | Independent code and viewer checks |
| Public Site (`site/`) | Site verification, wrapping, clipping, spacing, contrast and tap targets at 320, 360, 390 and 430 px | Read the page on a phone against the source | Walk the public address with Safari toolbars visible | Independent layout and first-visit checks |
| Install Guide & README | Run the documented commands in a clean environment through the health check and probe | Compare the page, Markdown, flags and defaults | Follow setup from a phone and open the installed app | Independent install and documentation checks |
| Desktop (`apps/desktop/`) | Blood tests, playback, server and approval scripts, `scripts/pictures.sh` | Read every picture and failure message | Build, draw and play a film on an Apple Silicon Mac, then walk the window on Linux | Independent code and viewer checks |
| TV Bridge | Bridge tests for delivery, playback events, next up and restore | Read prompts and failures on TV | Verify phone handoff on the simulator and playback on the TV | Independent contract and viewer checks |
| Ops Scripts | Run script tests, read-only probe and injected failures | Check diagnostics and recovery instructions for clarity and secrets | Verify the affected viewer flow after recovery, or record why it has no phone effect | Independent failure and recovery checks |

Run the hardware check before a device walk. Keep a screenshot for each changed
state. Background errors must identify the failed operation in stderr and private
status without exposing keys, addresses or response bodies.
