# Strimi

A self-hosted companion for watching your own media library with the people you
live with. One Rust program serves the API, the web app and the streams.

You can let friends in with an invite and a passkey, browse and ask for titles, read
what critics and friends think, play with adaptive quality and plain, styled or burned-in
subtitles, keep a diary, and set up a TV step by step. It installs on a phone from the
browser. See [What is not here yet](#what-is-not-here-yet).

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
| `STRIMI_PLAYBACK_SECRET` | | Shared with the media server plugin that reports playback from TVs |
| `STRIMI_MEDIA_UPSTREAM_USER_ID` | | Whose library to show to people who are not linked. Their places stay in Strimi |
| `STRIMI_REQUIRE_VIEWER_BINDING` | | `1` refuses people who are not linked |
| `STRIMI_GATE_SECRET` | | Shared with Caddy, for the setup below, and with programs that hand people over |
| `STRIMI_ADMIN_SECRET` | | Lets a private admin page in as the owner. See below |
| `STRIMI_VAPID_PUBLIC_KEY`, `STRIMI_VAPID_PRIVATE_KEY` | made once and kept | Keys that alerts are signed with |
| `STRIMI_VAPID_SUBJECT` | the public address | A `mailto:` or `https:` address for push services to write to |
| `STRIMI_WEB_DIR` | built in | Serve another build of the web app |
| `STRIMI_RATE_LIMIT` | `240` | Sign-ins, requests and the like that one address may make in a minute. The routes for connecting a TV and removing titles get a quarter of that. `0` for no limit |
| `STRIMI_CREDENTIAL_KEY` | made once and kept | 32 bytes in hex or base64 that seal app sign-ins |

Every secret can come from a file: add `_FILE` to the name.

To have [Caddy](https://caddyserver.com) send video straight from the media
server, use [`deploy/caddy/Caddyfile`](deploy/caddy/Caddyfile). Strimi still
approves every request.

### People, passkeys and devices

The first code signs the owner in. Everybody after that comes in with an invite
and makes a passkey, which signs them in from then on. Passkeys belong to the
host name in `STRIMI_PUBLIC_URL`, so set it first and keep it. Invites, friends and
sign-ins are under **Friends** on the You page, for the owner and admins. Each person's own
devices and passkeys are under **Devices**.

| | |
| --- | --- |
| **Invites** | Work once, for 1 to 30 days. Strimi makes an account on the media server for whoever uses one, and removes it if signing up fails |
| **Devices** | Friends can be on five at once, browsers and TVs together. A sixth has to replace one of them. A TV that other people use too can only be signed out on the TV. The owner has no limit, and can lift it for others |
| **Another device** | A code from a device that is signed in brings in one more, for 15 minutes, and gives it a passkey of its own |
| **Owner** | Manages everybody, and can make somebody an admin |
| **Admins** | Invite friends, and manage only the ones they invited. They see everybody in the list, and the sign-ins of themselves and the ones they manage |
| **Revoking** | Ends every session and stream at once. An account on the media server goes too if Strimi made it. One that was linked by hand is left alone |

`/api/manage` is for the owner and admins. `/api/admin` has the same routes, for the
owner and for a private admin page that sends `STRIMI_ADMIN_SECRET` as
`X-Strimi-Admin-Secret`. Without that setting only the owner gets in. The Caddyfile
takes the header off everything that comes from outside.

**Links to a title** (`/s/<token>`) take members straight there. Anybody else sees its
name and a way to sign in, and nothing about who sent it or whether it is here.

**Alerts** go through the push service of each browser, sealed so that it cannot
read them. Strimi only ever posts to the services browsers really use.

### More than the library

All of this is optional, and works by itself. `/api/capabilities` says what is there, and
the app only shows what can be used.

| Setting | |
| --- | --- |
| `STRIMI_REQUESTS_URL`, `STRIMI_REQUESTS_API_KEY` | A server that speaks the Seerr API. It takes requests, and is the catalog of titles that are not in the library |
| `STRIMI_RADARR_URL`, `STRIMI_RADARR_API_KEY`, `STRIMI_SONARR_URL`, `STRIMI_SONARR_API_KEY` | How far each download is, looking again, cancelling, and removing a title with its files |
| `STRIMI_CATALOG_PREFER_TMDB` | `1` uses the direct catalog first when a request service is also set |
| `STRIMI_ACQUIRE_CONFIG` | Path to a private JSON file, such as `/run/secrets/acquire.json` |
| `STRIMI_ACQUIRE_CONFIG_JSON` | The same settings supplied directly as JSON |
| `STRIMI_TMDB_API_KEY` | The catalog when there is no requests server, and reviews from TMDB |
| `STRIMI_MDBLIST_API_KEY` | Scores: 65 parts Metacritic and 35 parts Rotten Tomatoes |
| `STRIMI_TMDB_URL`, `STRIMI_PICTURES_URL` | Where the catalog and its pictures come from, for a mirror of your own. TMDB's own addresses unless set |
| `STRIMI_UNWATCHED_REQUEST_LIMIT` | How many titles a friend can have waiting that they have not started, `5` unless set. The owner has no limit |
| `STRIMI_TV_HOST` | The name TVs connect to, such as `tv.example.com`. Without it, the host in `STRIMI_PUBLIC_URL` |

**Without any of them** there is still the library, reviews by friends, the diary, and
Continue Watching. A request is then a wish, which comes true when the title appears.

**Who asked for a title** is only ever shown to the owner.

**Native requests** use the direct catalog key and one of the two acquisition
settings above. Leave both unset to keep using your existing request and
download services. Strimi refuses invalid settings or two sources at once.

A minimal file for planning library cleanup looks like this.

```json
{
  "roots": {
    "movies_dir": "/media/movies",
    "tv_dir": "/media/tv",
    "staging_dir": "/media/staging"
  },
  "retention": { "high_pct": 0.8, "low_pct": 0.7, "execute": false }
}
```

Use separate absolute folders on one volume. The media server must see the
same paths. For downloads, add your own `feeds` and matching `sabnzbd` or
`debrid` settings. Set `subtitles` for subtitle searches. See the
[field definitions and defaults](crates/strimi-acquire/src/config.rs).
Keep the file private. The worker keeps its state in `acquire.db` in the
data directory.

Run `strimi-server acquire status` to see request and transfer counts and
disk use as JSON. For an offline maintenance pass, use the same environment
and data directory with the server stopped so only one writer owns the database.

```sh
strimi-server retention --dry-run
strimi-server retention --execute
```

The first command also works as `strimi-server retention`. It lists space
to reclaim and seasons to fetch early. Neither command starts downloads.
Deletion requires both `--execute` and `retention.execute: true`. Enabling that
setting also permits automatic cleanup during regular server ticks. The example
plans cleanup above 80% use and aims for 70%. An incomplete inventory stops
cleanup. Favorites, active playback and Keep pins protect files.

While the server runs, use the private admin routes. Read `GET /api/admin/acquire/status`
or `GET /api/admin/retention/plan`. Send `POST /api/admin/acquire/tick` for a full
worker pass. `POST /api/admin/retention/run` takes `{}` for a preview or
`{"execute":true}` to apply an allowed cleanup. Pin a title with
`POST /api/admin/acquire/keep` and `{"mediaType":"movie","tmdbId":603}`.
Remove that pin with `DELETE /api/admin/acquire/keep/movie/603`.

**The diary** writes down every film that is watched to nine tenths in Strimi. It leaves
and comes in as a table that Letterboxd reads and writes too:
`/api/diary/export.csv` and `/api/diary/import.csv`. Importing the same table twice changes
nothing.

**Connect a TV** has a guide for ten kinds of device. A TV that shows six digits is let
in with them. Apps that want a name and a password get a sign-in of their own, kept
sealed in the database. Making the first one changes the password of that account on the
media server, so other apps have to sign in once more.

#### Bridges

Three addresses can point to services of your own. Strimi sends each of them
`STRIMI_BRIDGE_SECRET` as `X-Strimi-Bridge-Secret`, and does not start without it when one
is set. They answer in JSON.

| Setting | It answers |
| --- | --- |
| `STRIMI_RATINGS_BRIDGE_URL` | `POST /internal/ratings/batch` with `{"items": [{"mediaType": "movie", "id": 603}], "budgetMs": 1200}`: `{"complete": true, "ratings": {"movie:603": {"metacritic": 73, "rottenTomatoes": 83}}}` |
| `STRIMI_REVIEWS_BRIDGE_URL` | `GET /internal/reviews/movie/603?title=...`: `{"unreleased": false, "metacritic": {...}, "rottenTomatoes": {...}}` |
| `STRIMI_DIARY_SYNC_BRIDGE_URL` | `GET /internal/letterboxd/status?userId=...`, `PATCH` on `settings`, and `POST` on `connect`, `disconnect`, `sync` and `undo`. A Letterboxd password passes through once and is never kept here |

### Come over from the first Strimi

```sh
strimi-server migrate-v1 --source old/strimi.db --data-dir ./data --dry-run
strimi-server migrate-v1 --source old/strimi.db --data-dir ./data
```

It brings over friends with their passkeys, open invites, alerts with the keys they
are signed with, subtitle sizes, diaries, wishes, who asked for what, and what was cleared
from Continue Watching. Reviews are sealed in the old database. Set
`STRIMI_V1_CREDENTIAL_KEY` to the key it was run with, or they are left out and counted
under `reviewsLeftOut`. The old database is only read, and a dry run
changes nothing on either side. Friends who were handed over before stay the same
person and keep their places. If this Strimi runs with a `STRIMI_CREDENTIAL_KEY`, set
it here too, or the app sign-ins they made have to be made again.

Keep the same host name, or the old passkeys will not work. It can be run again, but
do that before people use the new one: names, limits and roles are taken from the old
database each time. Invites that were used or deleted there since an earlier run close
here too. Somebody who lost their place there after an earlier run has to be revoked
here as well.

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
open here. They are signed out on every device, their streams stop, and their passkeys
and codes for another device no longer work:

```sh
curl http://127.0.0.1:8640/api/internal/viewer-revoke \
  -H "X-Strimi-Gate-Secret: $STRIMI_GATE_SECRET" -H 'Content-Type: application/json' \
  -d '{"upstreamUserId": "4c9505fcd3a342b4b9eb64e957985eb8"}'
```

It answers 204, also for somebody who was never here. They can be handed over again
and add a new passkey, unless the owner revoked them here.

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
| `bench` | Test media, stand-ins for the media server and every other service, and the checks below |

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
code, gzipped, and one font that is kept from then on. Each page and the player arrive
when they are needed.

**Pictures.** Every poster and backdrop comes through Strimi, also the ones of titles that
are not in the library. A browser asks no other site for anything.

**Alerts.** `sw.js` shows them and opens the page they are about. It is only installed when
somebody turns alerts on, and keeps no copy of the app.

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

- Alerts for every new title. People hear about the ones they wished for.
- Looking up where somebody signed in from. Strimi writes down what the proxy in front says
  in `CF-IPCountry`, `X-Geo-Country`, `X-Geo-Region`, `X-Geo-City` and `X-Geo-ISP`. The
  Caddyfile takes these off, because anybody could send them. Set them there if yours knows.
- A check on a real iPhone. Safari's own HLS player, AirPlay, iPhone full screen, alerts
  and passkeys in Safari have code paths that no test here can reach.

## Licence

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your choice. Other
people's work is listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
