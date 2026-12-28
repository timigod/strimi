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
