# Contributing to Strimi

Keep each change focused. In the pull request, say what changes for someone using Strimi and how you checked it. Report [security problems privately](SECURITY.md).

## Licences and test media

- Original contributions are dual-licensed under `MIT OR Apache-2.0`.
- No GPL, LGPL or AGPL dependencies, including tools and test packages. Run `npm run check:licences` after building. It checks both lock files and the built app.
- Keep copyrighted commercial stills and videos out of tests, fixtures, screenshots and documentation. Use the [synthetic video generator](bench/fixtures/generate.mjs) or documented public-domain material.

## Run the checks

Use Node 22.12 or newer and the Rust toolchain in `rust-toolchain.toml`. The [local demo](README.md#try-it-locally-with-synthetic-test-video) and browser checks need FFmpeg, Fontconfig and DejaVu Sans.

```sh
npm ci
npm run verify
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --release --locked
npx playwright install chromium webkit
npm run bench
```

`npm run verify` builds the web app before Rust embeds it. It also checks types, unit tests, licences, copy, commit history and the 25 KiB first-visit budget.

The bench plays real video in Chromium and WebKit and checks streaming through Caddy. On Linux x86-64 it can download and verify Caddy. Elsewhere, set `STRIMI_CADDY_BIN` to your Caddy executable. After a visible change, inspect `bench/out/screenshots`.

## Change a rule

Put decisions that depend only on their inputs in [`packages/core`](packages/core). Register each module in [`semantic/mutation.json`](semantic/mutation.json). For each changed module, replace `<module>` with its registered name and run both checks.

```sh
npm run coverage:task -- <module>
npm run mutation:task -- <module>
```

Cover 100% of lines and branches and catch 100% of mutations. Test the server in `crates/strimi-server/tests` and the app in `bench/browser`.

## Commits

Follow [AGENTS.md](AGENTS.md). Make one change per commit, explain what changed and why, and name the people responsible as authors. Leave out credit lines. Enable the local check with `git config core.hooksPath .githooks`.
