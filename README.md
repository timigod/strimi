# Strimi

A self-hosted companion for watching your own media library with the people you
live with. One Rust program serves the API, the web app and the streams.

This is an early foundation. You can sign in, browse a library, play it with
adaptive quality, use plain, styled and burned-in subtitles, skip intros, and
stop any stream at once. See [What is not here yet](#what-is-not-here-yet).

## Try it

You need Node 22.12 or newer, Rust (`rust-toolchain.toml` picks the version)
and ffmpeg.

```sh
npm ci
npm run build                    # the web app, which the program has built in
cargo build --release
npm run demo                     # http://127.0.0.1:8640, with made-up titles
```

The demo makes its own short test videos. Nothing is downloaded.

## Run it with your library

```sh
export STRIMI_MEDIA_UPSTREAM_URL=http://media:8096
export STRIMI_MEDIA_UPSTREAM_TOKEN_FILE=/run/secrets/media-token
strimi-server serve
strimi-server sign-in-code Ada   # a code for Ada: 15 minutes, one use
```

The media server is any server that speaks the Jellyfin API. So far this has
been checked only against the stand-in in `bench/lib/media-server.mjs`.

| Setting | Default | |
| --- | --- | --- |
| `STRIMI_BIND` | `127.0.0.1:8640` | Address to listen on |
| `STRIMI_DATA_DIR` | `./data` | Database and keys, readable only by its owner |
| `STRIMI_PUBLIC_URL` | | Address people use, when behind a proxy |
| `STRIMI_MEDIA_UPSTREAM_URL` | | The media server |
| `STRIMI_MEDIA_UPSTREAM_TOKEN` | | Its key. Never sent to a browser |
| `STRIMI_MEDIA_UPSTREAM_USER_ID` | | Whose library to show, if the key needs one |
| `STRIMI_GATE_SECRET` | | Shared with Caddy, for the setup below |
| `STRIMI_WEB_DIR` | built in | Serve another build of the web app |

Both secrets can come from a file: add `_FILE` to the name.

To have [Caddy](https://caddyserver.com) send video straight from the media
server, use [`deploy/caddy/Caddyfile`](deploy/caddy/Caddyfile). Strimi still
approves every request.

### Container

```sh
docker build -t strimi .
docker run -p 8640:8640 -v strimi:/data \
  -e STRIMI_PUBLIC_URL -e STRIMI_MEDIA_UPSTREAM_URL -e STRIMI_MEDIA_UPSTREAM_TOKEN strimi
```

The image holds one static program and runs as an ordinary user.

## How it fits together

| Folder | |
| --- | --- |
| `crates/strimi-server` | Axum and SQLite. Sessions, watch leases, stream signing, playlist rewriting |
| `packages/core` | Rules with no browser in them: quality switching, subtitles, preferences |
| `apps/web` | The SolidJS app |
| `bench` | Test media, a stand-in media server, and the checks below |

**Streams.** Watching something opens a lease. Every playlist, segment, font
and preview address is signed for that lease and expires. Before each one is
served, the server checks that the lease and the session behind it are still
good. Signing out or revoking a lease refuses the next request and stops the
encoding on the media server. So does silence: a player that has not been heard
from for 90 seconds loses its stream, and asks for a new one when it is back. Playlists are rebuilt from known tags only, so
nothing from the media server's own addresses or keys reaches the browser.

**One video element.** The player, its subtitle canvas and its caption track
are made once and never replaced. That keeps sound allowed on iPhones after the
first tap, and lets quality or subtitles change without closing the player.

**A small shell.** The first visit downloads at most 25 KiB of HTML, CSS and
code, gzipped. The player arrives when somebody presses play.

**Subtitles.** Plain ones are drawn by the app in the size and style you pick.
Styled ones (ASS and SSA) are drawn on a canvas with the browser's own text, in
the fonts that came with the video. Place, font, size, colour, weight and slant
are kept. Movement, fades, karaoke and drawn shapes are not: those lines stand
still, and the shapes are left out.

## Work on it

```sh
npm run demo                     # the server, on port 8640
npm run dev --workspace @strimi/web   # the web app with live reload, in another terminal

npm run verify                   # types, unit tests, build, bundle budget, licences, copy and history rules
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

The rules in `packages/core` also have to pass `npm run coverage:task -- <module>`
and `npm run mutation:task -- <module>` at 100% when they change. The modules are
listed in `semantic/mutation.json`.

The full check plays real video in Chromium and WebKit at three sizes, and
checks the stream rules directly and through Caddy. It downloads Caddy once and
verifies its checksum. On anything but 64-bit Intel or AMD Linux, set
`STRIMI_CADDY_BIN`.

```sh
npx playwright install chromium webkit
npm run bench
```

Screenshots go to `bench/out/screenshots`. Measurements go to
[`bench/baselines/scorecard.json`](bench/baselines/scorecard.json).

## What is not here yet

- Passkeys. Signing in uses a one-time code from the server.
- Requests, downloads and library management.
- Artwork. Posters are generated colours.
- A check on a real iPhone. Safari's own HLS player, AirPlay and iPhone full
  screen have code paths that no test here can reach.

## Licence

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your choice. Other
people's work is listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
