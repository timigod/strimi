<p align="center"><a href="https://strimi.org"><img src="site/public/og.png" alt="Strimi. Your own streaming service." width="840"></a></p>

# Strimi

Strimi runs in front of your Jellyfin media server. One Rust binary serves the API, embedded web app, adaptive browser player, and optional request and disk management tools. Watch in a browser, [Strimi Desktop](#strimi-desktop), or a compatible TV app.

[See what Strimi does](https://strimi.org). A coding agent can install it for you. Give the agent [strimi.org/install.md](https://strimi.org/install.md).

## Strimi Desktop

Strimi Desktop is a native app for Apple Silicon Macs and x86_64 Linux. It's written in Blood `0.0.29` and uses `libmpv` for playback. The interface uses Metal on macOS and Vulkan on Linux.

To build and run the app, follow the quick start for your platform in [apps/desktop/README.md](apps/desktop/README.md).

## Quickstart

You need Docker Compose, curl, OpenSSL, a domain pointing at your server with ports 80 and 443 open, and a media server that speaks the Jellyfin API. [Starting without a media server?](#start-with-jellyfin)

### 1. Download the config files

Start in a fresh folder. These commands download the [Compose file](https://github.com/timigod/strimi/blob/main/deploy/compose.example.yml) and [Caddyfile](https://github.com/timigod/strimi/blob/main/deploy/caddy/Caddyfile).

```sh
mkdir -m 700 strimi && cd strimi && mkdir caddy &&
base=https://github.com/timigod/strimi/raw/main/deploy &&
curl -fsSL "$base/compose.example.yml" -o compose.yaml &&
curl -fsSL "$base/caddy/Caddyfile" -o caddy/Caddyfile
```

The image runs as `65532:65532` and owns the private `strimi-data` volume mounted at `/data` (mode `0700`). Docker creates it for you.

### 2. Create a private settings file

Run this once. OpenSSL generates the secret Strimi shares with Caddy.

```sh
test ! -e .env && install -m 600 /dev/null .env && cat > .env <<EOF_ENV
STRIMI_PUBLIC_URL=https://watch.example.com
STRIMI_MEDIA_UPSTREAM_URL=http://192.168.1.20:8096
STRIMI_MEDIA_UPSTREAM_TOKEN=REPLACE_ME
STRIMI_GATE_SECRET=$(openssl rand -hex 32)
EOF_ENV
```

Edit `.env`. Set your public HTTPS address and a media server URL that both containers can reach. Use URLs without a path or trailing slash. Replace `REPLACE_ME` with a server API key. In Jellyfin, create one under **Dashboard**, **API Keys**.

### 3. Start Strimi and create the owner account

Replace `USER_ID` with your media server user ID. In Jellyfin, select your account under **Dashboard**, **Users**, then copy the ID from the address bar.

```sh
docker compose up -d --wait &&
docker compose exec strimi /usr/local/bin/strimi-server \
  sign-in-code Owner --upstream-user USER_ID
```

Open your public address, choose **Use a code instead**, and enter the code. It works once and expires after 15 minutes. The first code creates the owner account. Add a passkey under **You**, then **Devices**.

**Keep the same domain.** Passkeys are tied to that host. Stop Strimi and back up the private `strimi-data` volume (`/data`) and `.env`. Back up your media separately. [Backup and restore commands](https://strimi.org/install#back-up-and-restore).

### Start with Jellyfin

The optional `jellyfin` profile runs Jellyfin on the Compose network. Follow steps 1 and 2 above. Set `STRIMI_MEDIA_UPSTREAM_URL=http://media:8096` and add `COMPOSE_PROFILES=jellyfin` to `.env`. Leave the key placeholder in place for now.

```sh
mkdir -p media/movies media/tv
docker compose up -d media
docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$(docker compose ps -q media)"
```

On a Linux Docker host, open the printed container address on port 8096 over HTTP. From another computer, forward that port over SSH to the container address. Jellyfin has no public port in this setup.

Add `/media/movies` and `/media/tv` as libraries, then enter your server API key in `.env` and continue with step 3. Jellyfin reads `./media` but cannot change it. Strimi needs no access to that folder for playback.

## Watch with friends

- **Library and playback sync.** Each viewer uses their own media server account, library, watch history, and playback position. Resume reads progress saved on the media server, so TV resume depends on the TV app saving progress back to the media server. The optional playback plugin reports finished movies to your diary rather than moving resume positions. Use a server API key so playback is reported for the correct account.
- **Invites.** Open **You**, then **Friends**. Each invite works once. Choose 1, 7, or 30 days in the app. The API accepts any whole number from 1 to 30 days. Joining creates a passkey and a media server account.
- **Access.** Remove a friend to end their Strimi sessions immediately. To cut off direct TV access, remove manually linked accounts and TV logins on the media server. If Strimi created the account, direct access can continue until removal finishes.
- **Devices.** Friends can use up to five counted device slots at once across browsers and TVs (synced Infuse registrations under a saved app login share one slot). Adding another counted device requires removing one first. The owner has no device limit and can change or remove each friend's limit. A signed-in device can authorize another device to add its own passkey with a code.
- **TV connections.** Compatible apps show a six-digit Quick Connect code. For Samsung TVs made before 2021 or TVs without a compatible app, use a streaming stick. Infuse uses a username and password. Generating or resetting credentials in Connect changes the media server password immediately, even before TV sign-in. Strimi uses the existing username. Viewing saved credentials leaves the password unchanged. Set `STRIMI_TV_HOST` to an HTTPS host the TV can reach, such as `tv.example.com`. TV apps need their own route to the media server. The supplied Caddyfile serves Strimi only.
- **Playback.** Up Next uses credit markers to time the next episode prompt. It can miss short post-credits scenes. Streaming quality adapts during playback. Choose the audio track, plain subtitles, styled ASS or SSA subtitles with embedded fonts, or subtitles burned into the video by the media server.
- **Automatic subtitles.** For audio in another language, Strimi turns on English subtitles when available. For English audio, only forced signs appear. If Strimi cannot identify the audio language, subtitles stay off.
- **Diary.** Strimi logs finished movies it can match to a TMDB ID. Import or export a Letterboxd CSV under **You**, **Diary**. The routes are `POST /api/diary/import.csv` and `GET /api/diary/export.csv`. Importing the same file twice does not create duplicates.
- **Reviews and alerts.** Friends can review titles and enable alerts for requested titles that become available. Only the owner can see who requested each title.
- **Title links.** Signed-in friends open a shared title directly. Chat previews can show its public details (year, poster, and synopsis), while signed-out browsers go straight to sign-in. Neither reveals who shared it or whether it is in your library.

## Requests and disk space

You can watch your library without a catalog key, download service, or writable media folder. In playback-only mode, use **Tell me** on missing catalog titles for arrival alerts. **Add to Strimi** requires Seerr or built-in requests. A TMDB key alone enables catalog search. Requests submitted directly through the API can stay pending until the title arrives. `GET /api/capabilities` reports which features are available.

Friends can queue up to five unwatched requests at a time by default. Change this with `STRIMI_UNWATCHED_REQUEST_LIMIT`. With built-in downloads enabled, Strimi prepares the next season after someone watches most of the current one.

### Use Strimi's built-in request manager

1. Set `STRIMI_TMDB_API_KEY` in `.env` to enable the catalog. Save [acquire.example.json](deploy/acquire.example.json) as `acquire.json` beside `compose.yaml`, and keep the file private.
2. Replace the example URLs and keys, and keep only the services you use. Pair a `newznab` feed with `sabnzbd`. For cloud transfers, use a `torznab` feed and the optional `debrid` section. Configure `subtitles` to fetch missing subtitles in your preferred languages. Strimi does not include media sources.
3. Create the folders from the example and check the permissions below. Uncomment `STRIMI_ACQUIRE_CONFIG` and both mounts under `strimi` in the Compose file, then run `docker compose up -d`.

**This configuration gives Strimi write access to your media files.** Use separate folders on one filesystem so Strimi can hard-link finished downloads into the library. The media server must use the same library paths. The download client's finished folder must match `complete_dir` as seen by Strimi.

Give `65532:65532` read access to the config and write access to the media folders. To use your own user ID, follow the `user` and `/data` comments in the Compose file. If you change the mount after setup, stop Strimi and copy the existing data into the new folder first.

**Disk cleanup starts in preview mode.** Above 80% disk usage, Strimi plans deletions to get back to 70% if possible. After the grace period, Strimi can remove finished and unwatched movies and seasons. A season counts as finished when everyone who started it has finished it, even if someone else never started. Favorites, pinned titles, and active playback are protected.

Pin titles through the private admin API. The app has no Pin button. An incomplete library inventory prevents cleanup. [Grace periods and pin commands](https://strimi.org/install#disk-cleanup).

```sh
docker compose exec strimi /usr/local/bin/strimi-server acquire status
```

To check the configured media server, catalog, feeds and transfer clients while Strimi runs, use the read-only probe. It prints JSON and exits with a failure if any check fails or no service is configured. Feed numbers follow the enabled feeds in configuration order. The probe never opens the database or starts a transfer.

```sh
docker compose exec strimi /usr/local/bin/strimi-server probe --json
```

To preview cleanup manually, stop the server so only one process writes to `/data/acquire.db`. The image already provides the `strimi-server` executable.

```sh
docker compose stop strimi
docker compose run --rm --no-deps strimi retention --dry-run
docker compose up -d strimi
```

Running `retention` without flags also previews the plan. Neither a preview nor `retention --execute` starts downloads. **Setting `retention.execute` to `true` enables permanent deletion with `--execute` and automatic cleanup while the server runs.** Keep a backup of anything you cannot replace.

**Remove from Strimi** is a separate action. The owner can delete a title for everyone only when Strimi manages all its files and nobody is watching. This also works when automatic cleanup is disabled.

### Connect existing request services

Leave `STRIMI_ACQUIRE_CONFIG` and `STRIMI_ACQUIRE_CONFIG_JSON` unset to use Seerr for requests and its catalog. Connect Radarr for movies or Sonarr for shows to see progress and retry or cancel requests. Strimi cannot remove library files managed by these services. Add each URL under `strimi.environment` and reference its key from the private `.env` file, as in the [installation guide](https://strimi.org/install#connect-existing-request-services).

| Service | Settings |
| --- | --- |
| Seerr | `STRIMI_REQUESTS_URL`, `STRIMI_REQUESTS_API_KEY` |
| Radarr | `STRIMI_RADARR_URL`, `STRIMI_RADARR_API_KEY` |
| Sonarr | `STRIMI_SONARR_URL`, `STRIMI_SONARR_API_KEY` |

## How it works

| Folder | What it does |
| --- | --- |
| [`crates/strimi-server`](crates/strimi-server) | Serves the app and API with Axum, stores accounts, passkeys, sessions, stream leases, and diaries in SQLite, and rewrites playlists. |
| [`crates/strimi-acquire`](crates/strimi-acquire) | Searches feeds, tracks transfers, imports files, fetches subtitles and plans disk cleanup. |
| [`apps/web`](apps/web) | The SolidJS app and adaptive browser player. |
| [`packages/core`](packages/core) | Rules for quality changes, subtitles and preferences, independent of the browser. |
| [`deploy`](deploy) | Compose, Caddy and optional request settings. |
| [`bench`](bench) | Synthetic media, service test doubles, and checks in real browsers. |

**Streaming.** Strimi signs short-lived URLs for each playback lease. Caddy checks every segment, preview, and font request with Strimi before fetching the content directly. Playlists and subtitles go through Strimi. The browser never receives the internal media server address or API key. If you add the optional TV host block for direct TV apps, that hostname exposes the media server directly under its own authentication. [How access is checked](SECURITY.md).

**In the browser.** The first visit has a 25 KiB gzip budget for HTML, CSS, and JavaScript, excluding the font. Pages and the player load on demand. One video element stays in place when quality or subtitles change. Posters and backdrops are served through Strimi.

## Server reference

<details>
<summary>Environment variables</summary>

Add extra settings to the `strimi` service's `environment` section. Compose only passes the values named there. For server secrets, set `NAME_FILE` to a readable file instead of `NAME`, for example `STRIMI_MEDIA_UPSTREAM_TOKEN_FILE`. A file takes precedence. Caddy needs the gate secret itself.

| Setting | What it controls |
| --- | --- |
| `STRIMI_BIND` | The listening address, defaulting to loopback port 8640 or all interfaces in the image. |
| `STRIMI_DATA_DIR` | The location of private databases and keys, defaulting to `./data` or `/data` in the image. |
| `STRIMI_WEB_DIR` | An alternative web build to serve instead of the embedded app. |
| `STRIMI_PUBLIC_URL` | The public HTTPS origin used for passkeys, links, and secure cookies. |
| `STRIMI_MEDIA_UPSTREAM_URL`, `STRIMI_MEDIA_UPSTREAM_TOKEN` | The media server address and its API key. |
| `STRIMI_REQUIRE_VIEWER_BINDING` | Set to `1` to require a linked account for library access, as in the example. |
| `STRIMI_MEDIA_UPSTREAM_USER_ID` | The shared library for unlinked viewers when binding is optional, with their playback positions kept in Strimi. |
| `STRIMI_TV_HOST` | The TV host with an optional port, defaulting to the public host. |
| `STRIMI_GATE_SECRET` | The secret shared with Caddy and trusted viewer handoff clients. |
| `STRIMI_PLAYBACK_SECRET` | The secret shared with a media server plugin for TV playback, scores, and request information. |
| `STRIMI_ADMIN_SECRET` | An optional secret that gives a private admin service owner access. |
| `STRIMI_CREDENTIAL_KEY` | A 32-byte hex or base64 key used to encrypt app logins, generated and stored when omitted. |
| `STRIMI_VAPID_PUBLIC_KEY`, `STRIMI_VAPID_PRIVATE_KEY` | Push signing keys, which you can set together or let Strimi generate and store. |
| `STRIMI_VAPID_SUBJECT` | A push contact starting with `mailto:` or `https:`, defaulting to the public HTTPS origin or project repository. |
| `STRIMI_RATE_LIMIT` | Writes per minute per address and route group, defaulting to 240, with a quarter of that limit for TV sign-ins and title removal; `0` disables rate limiting. |
| `STRIMI_DEMO` | Set to `1` to allow guest sessions in local demos only. |
| `STRIMI_ACQUIRE_CONFIG`, `STRIMI_ACQUIRE_CONFIG_JSON` | The path to a private JSON file or the JSON itself; set only one. |
| `STRIMI_TMDB_API_KEY` | The key for the direct catalog and TMDB reviews, with native requests using the direct catalog. |
| `STRIMI_CATALOG_PREFER_TMDB` | Set to `1` to prefer the direct catalog when Seerr is also configured. |
| `STRIMI_TMDB_URL`, `STRIMI_PICTURES_URL` | Alternative catalog and artwork addresses for a mirror. |
| `STRIMI_MDBLIST_API_KEY` | The key for scores weighted 65% Metacritic and 35% Rotten Tomatoes. |
| `STRIMI_UNWATCHED_REQUEST_LIMIT` | Unstarted requests per friend, from 1 to 1000, defaulting to 5 with no owner limit. |

The [Compose file](deploy/compose.example.yml) sets Caddy's `STRIMI_SITE`, `STRIMI_APP` and `STRIMI_MEDIA` to the public origin, Strimi service and media server respectively. See [server configuration](crates/strimi-server/src/config.rs) for the full rules.

</details>

<details>
<summary>Owner and admin routes</summary>

`/api/manage` accepts owner and admin sessions. Admins manage friends they invited and can issue a recovery code for any account except an owner's. `POST /api/manage/users/{id}/sign-in-code` is available only here.

`/api/admin` accepts an owner session or a private service sending `STRIMI_ADMIN_SECRET` in `X-Strimi-Admin-Secret`. Both prefixes have these [management routes](crates/strimi-server/src/manage.rs).

| Method | Path under either prefix |
| --- | --- |
| GET | `/friends`, `/friends/{id}/devices`, `/invites`, `/activity`, `/health` |
| PATCH | `/friends/{id}` |
| POST | `/friends/{id}/revoke`, `/invites`, `/invites/{hash}/cancel` |
| DELETE | `/friends/{id}/devices/{kind}/{device_id}` |

When native requests are enabled, use these routes while Strimi is running.

| Request | What it does |
| --- | --- |
| `GET /api/admin/acquire/status` | Show requests, transfers and disk use. |
| `POST /api/admin/acquire/tick` | Run a full worker pass, including any enabled cleanup. |
| `GET /api/admin/retention/plan` | Preview cleanup. |
| `POST /api/admin/retention/run` | Send `{}` for a preview or `{"execute":true}` to apply it if deletion is enabled. |
| `POST /api/admin/acquire/keep` | Protect a title with `{"mediaType":"movie","tmdbId":603}`. |
| `DELETE /api/admin/acquire/keep/movie/603` | Remove that protection. |

</details>

<details>
<summary>Private handoff, media server plugins and bridges</summary>

Keep `/api/internal` private. Caddy returns 404 there. A trusted service calls Strimi directly with `X-Strimi-Gate-Secret` and a JSON body. Replace `USER_ID` with the 32 hexadecimal digits of the media server user ID. That ID identifies the person even if their name changes.

| Request | Body and result |
| --- | --- |
| `POST /api/internal/viewer-handoff` | `{"name":"Viewer","upstreamUserId":"USER_ID"}` returns `code` and `expiresAt` with status 201. The code works once for two minutes. |
| `POST /api/internal/viewer-revoke` | `{"upstreamUserId":"USER_ID"}` ends sessions and streams and invalidates passkeys and codes. Returns 204 even for an unknown ID. |

A later handoff can grant access again unless the owner revoked the account. A same-site page can open `/app/watch/<id>` with `back=/app/...` for the return path and `fallback=/watch/...` for another player.

A media server plugin sends `STRIMI_PLAYBACK_SECRET` as `X-Strimi-Playback-Secret` for `POST /api/internal/playback`, `GET /api/internal/ratings` and `GET /api/internal/added-by`.

For optional services of your own, set `STRIMI_BRIDGE_SECRET`. Strimi sends it as `X-Strimi-Bridge-Secret` and refuses to start without it if any bridge is set. These [JSON routes](crates/strimi-server/src/bridges.rs) belong to the other service.

| Setting | Requests Strimi sends |
| --- | --- |
| `STRIMI_RATINGS_BRIDGE_URL` | `POST /internal/ratings/batch` |
| `STRIMI_REVIEWS_BRIDGE_URL` | `GET /internal/reviews/movie/603?title=...` or the equivalent for TV |
| `STRIMI_DIARY_SYNC_BRIDGE_URL` | Under `/internal/letterboxd`, `GET /status?userId=...`, `PATCH /settings` and `POST` to `/connect`, `/disconnect`, `/sync` or `/undo` |

</details>

<details>
<summary>Migrating from an earlier Strimi database</summary>

Back up both databases and keep the same host for passkeys. Before people use the new server, run the following with its data directory and credentials.

```sh
strimi-server migrate-v1 --source old/strimi.db --data-dir ./data --dry-run
strimi-server migrate-v1 --source old/strimi.db --data-dir ./data
```

The source is read-only. The dry run changes neither database. Set `STRIMI_V1_CREDENTIAL_KEY` to the old key to import encrypted reviews. Otherwise the summary counts them under `reviewsLeftOut`. Supply the new server's `STRIMI_CREDENTIAL_KEY` if it uses one so app logins still work.

Running it again reapplies names, limits and roles and closes invites used or deleted since the last run. Revoke anyone who lost access after an earlier import on the new server too.

</details>

## Run a local demo

You need Node 22.13 or newer, the Rust toolchain in `rust-toolchain.toml`, FFmpeg, Fontconfig, and DejaVu Sans. Run these commands from the repository root.

```sh
npm ci
npm run build
cargo build --release --locked
npm run demo
```

Open the printed address. The demo generates short test videos and uses a temporary library. Stop it with Ctrl+C.

## Current limitations

- No built-in Cast receiver. **Connect a TV** guides you through signing in to a TV app.
- Arrival alerts cover titles you follow or request.
- The browser subtitle renderer does not support animated ASS effects, karaoke, or vector drawings. Moving text stays at its starting position.
- Sign-in locations are not looked up automatically. Strimi can display location headers supplied by a trusted proxy. The example configuration strips them.

[Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Third-party notices](THIRD_PARTY_NOTICES.md)

## License

Dual-licensed under [MIT](LICENSE-MIT) and [Apache 2.0](LICENSE-APACHE).
