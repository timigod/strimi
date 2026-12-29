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
export STRIMI_REQUIRE_VIEWER_BINDING=1
strimi-server serve
strimi-server sign-in-code Ada --upstream-user 4c9505fcd3a342b4b9eb64e957985eb8
```

The last line prints a code for Ada that works once, for 15 minutes. It also
says who Ada is on the media server. From then on Strimi asks for everything as
that user: their library, their place in each title, and what they have watched.
A film paused in another app goes on here from the same second, and the other
way round.

The media server is any server that speaks the Jellyfin API. This was checked
against Jellyfin 12.4 and the stand-in in `bench/lib/media-server.mjs`.

Use an API key as the token. It belongs to nobody, so Strimi can write each
person's place to their own record. With somebody's own token, only that person
shows up as playing something. Places are still saved for everybody.

| Setting | Default | |
| --- | --- | --- |
| `STRIMI_BIND` | `127.0.0.1:8640` | Address to listen on |
| `STRIMI_DATA_DIR` | `./data` | Database and keys, readable only by its owner |
| `STRIMI_PUBLIC_URL` | | Address people use, when behind a proxy |
| `STRIMI_MEDIA_UPSTREAM_URL` | | The media server |
| `STRIMI_MEDIA_UPSTREAM_TOKEN` | | Its key. Never sent to a browser |
| `STRIMI_MEDIA_UPSTREAM_USER_ID` | | Whose library to show to people who are not linked. Their places stay in Strimi |
| `STRIMI_REQUIRE_VIEWER_BINDING` | | `1` refuses people who are not linked |
| `STRIMI_GATE_SECRET` | | Shared with Caddy, for the setup below, and with programs that hand people over |
| `STRIMI_ADMIN_SECRET` | | Lets a private admin page in as the owner. See below |
| `STRIMI_VAPID_PUBLIC_KEY`, `STRIMI_VAPID_PRIVATE_KEY` | made once and kept | Keys that alerts are signed with |
| `STRIMI_VAPID_SUBJECT` | the public address | A `mailto:` or `https:` address for push services to write to |
| `STRIMI_WEB_DIR` | built in | Serve another build of the web app |

Every secret can come from a file: add `_FILE` to the name.

To have [Caddy](https://caddyserver.com) send video straight from the media
server, use [`deploy/caddy/Caddyfile`](deploy/caddy/Caddyfile). Strimi still
approves every request.

### People, passkeys and devices

The first code signs the owner in. Everybody after that comes in with an invite
and makes a passkey, which signs them in from then on. Passkeys belong to the
host name in `STRIMI_PUBLIC_URL`, so set it first and keep it. These are routes for
now. The app does not show them yet.

| | |
| --- | --- |
| **Invites** | Work once, for 1 to 30 days. Strimi makes an account on the media server for whoever uses one, and removes it if signing up fails |
| **Devices** | Friends can be on five at once, browsers and TVs together. A sixth has to replace one of them. The owner has no limit, and can lift it for others |
| **Another device** | A code from a device that is signed in brings in one more, for 15 minutes, and gives it a passkey of its own |
| **Owner** | Manages everybody, and can make somebody an admin |
| **Admins** | Invite friends, and manage only the ones they invited. They see everybody in the list and who signed in from where |
| **Revoking** | Ends every session and stream at once. An account on the media server goes too if Strimi made it. One that was linked by hand is left alone |

`/api/manage` is for the owner and admins. `/api/admin` has the same routes, for the
owner and for a private admin page that sends `STRIMI_ADMIN_SECRET` as
`X-Strimi-Admin-Secret`. Without that setting only the owner gets in. The Caddyfile
takes the header off everything that comes from outside.

**Links to a title** (`/s/<token>`) take members straight there. Anybody else sees its
name and a way to sign in, and nothing about who sent it or whether it is here.

**Alerts** go through the push service of each browser, sealed so that it cannot
read them. Strimi only ever posts to the services browsers really use.

### Come over from the first Strimi

```sh
strimi-server migrate-v1 --source old/strimi.db --data-dir ./data --dry-run
strimi-server migrate-v1 --source old/strimi.db --data-dir ./data
```

It brings over friends with their passkeys, open invites, alerts with the keys they
are signed with, and subtitle sizes. The old database is only read, and a dry run
changes nothing on either side. Friends who were handed over before stay the same
person and keep their places.

Keep the same host name, or the old passkeys will not work. It can be run again, but
do that before people use the new one: names, limits and roles are taken from the old
database each time. Somebody who lost their place there after an earlier run has to
be revoked here as well.

### Hand somebody over from another program

A program that already knows who somebody is can send them here signed in. It
asks for a code that works once, for two minutes:

```sh
curl http://127.0.0.1:8640/api/internal/viewer-handoff \
  -H "X-Strimi-Gate-Secret: $STRIMI_GATE_SECRET" -H 'Content-Type: application/json' \
  -d '{"name": "Ada", "upstreamUserId": "4c9505fcd3a342b4b9eb64e957985eb8"}'
```

The id alone says who it is. The name is what Strimi calls them from then on, and
two people can have the same one.

When somebody loses their place in that program, it can end everything they have
open here. They are signed out on every device and their streams stop:

```sh
curl http://127.0.0.1:8640/api/internal/viewer-revoke \
  -H "X-Strimi-Gate-Secret: $STRIMI_GATE_SECRET" -H 'Content-Type: application/json' \
  -d '{"upstreamUserId": "4c9505fcd3a342b4b9eb64e957985eb8"}'
```

It answers 204, also for somebody who was never here. They can be handed over again,
unless the owner revoked them here.

Keep `/api/internal` off the public address. The Caddyfile above does.

A page on the same site can open `/app/watch/<id>` with two addresses of its own:

| | |
| --- | --- |
| `?back=/app/...` | Where Back leads |
| `?fallback=/watch/...` | Another player, offered under Quality and when a film does not play |

Somebody who is no longer signed in is offered these instead of a sign in. Each has
to be a plain path that starts as shown, with no slash, backslash or percent sign in code.
Anything else is ignored.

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
| `crates/strimi-server` | Axum and SQLite. People, passkeys, sessions, watch leases, stream signing, playlist rewriting |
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

**One place in every app.** Opening, pausing and closing the player are reported
to the media server as they happen, and each place is written to the viewer's own
record. A write that fails is tried again for a quarter of an hour. When a title
opens, the later of the two places counts: the media server's, or Strimi's own.
Past nine tenths a title is marked as watched, once.

**One video element.** The player, its subtitle canvas and its caption track
are made once and never replaced. That keeps sound allowed on iPhones after the
first tap, and lets quality or subtitles change without closing the player.

**A small shell.** The first visit downloads at most 25 KiB of HTML, CSS and
code, gzipped. The player arrives when somebody presses play.

**Sound and subtitles to start with.** English sound comes before a dub that the
file marks. A track that describes the picture is only picked when there is no
ordinary one, and commentary when there is nothing else. Without English, the
file decides. Subtitles start in English when the sound is in another language.
With English sound, only a track of signs and foreign lines is on, or an English
one that the file marks. Names say the language and what sets a track apart,
never what the file calls it.

**Subtitles.** Plain ones are drawn by the app in the size and style you pick.
Styled ones (ASS and SSA) are drawn on a canvas with the browser's own text, in
the fonts that came with the video. Place, font, size, colour, weight and slant
are kept. Movement, fades, karaoke and drawn shapes are not: those lines stand
still, and the shapes are left out. They can also be shown plain, in your own
size and style.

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

- Pages for passkeys, devices, invites, alerts and shared titles. The server has the
  routes, and the app still signs in with a one-time code.
- Places in the list of who signed in. It has addresses, and nothing looks up where
  they are.
- Requests, downloads and library management.
- Artwork in the app. The server passes it on, and posters are still generated colours.
- A check on a real iPhone. Safari's own HLS player, AirPlay and iPhone full
  screen have code paths that no test here can reach.

## Licence

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your choice. Other
people's work is listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
