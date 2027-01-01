# Install Strimi

Strimi is a self-hosted streaming app for movies and shows on a Jellyfin-compatible media server. One Rust binary serves the web app and API. This guide installs Strimi with Docker Compose and Caddy, then creates the owner account.

- Page: {{SITE}}
- Source: {{REPO}}
- Image: `{{IMAGE}}:latest`
- License: Dual-licensed under MIT and Apache 2.0.

## Before you start

You need:

- A Linux machine with Docker Compose, curl, and OpenSSL.
- A media server that supports the Jellyfin API.
- A domain name that points to the machine, with ports 80 and 443 open. Passkeys require HTTPS.

If you are a coding agent, ask the owner for these details first and wait for the answers:

1. Where is the media server? For example, `http://192.168.1.20:8096`.
2. Which public address will people use? For example, `watch.example.com`.
3. Will TVs connect? They need a second host name, such as `tv.example.com`.
4. Should Strimi handle requests, downloads, and disk cleanup? If so, which services does the owner already use?
5. Which media server account belongs to the owner?

Follow these security rules:

- Let the owner enter API keys in the config files. Never print keys or place them on a command line.
- Keep disk cleanup in preview mode until the owner has reviewed the plan and explicitly enabled deletion.
- If another service already uses port 80 or 443, stop and ask the owner how to proceed.

Choose the public host name carefully. Passkeys are tied to it. Changing the host name requires everyone to create new passkeys.

## 1. Download the config files

Start in a fresh folder. These commands download the [Compose file]({{REPO}}/blob/main/deploy/compose.example.yml) and [Caddyfile]({{REPO}}/blob/main/deploy/caddy/Caddyfile).

```sh
mkdir -m 700 strimi && cd strimi && mkdir caddy &&
base={{REPO}}/raw/main/deploy &&
curl -fsSL "$base/compose.example.yml" -o compose.yaml &&
curl -fsSL "$base/caddy/Caddyfile" -o caddy/Caddyfile
```

The image runs as `65532:65532` and owns the private `strimi-data` volume mounted at `/data` (mode `0700`). Docker creates it for you.

## 2. Create a private settings file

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

Use a server API key so Strimi can report playback for each linked user.

- `localhost` inside a container refers to that container. Use the host machine's address, or put the media server on the same Docker network and use its service name.
- `STRIMI_REQUIRE_VIEWER_BINDING` rejects viewers who are not linked to a media server account.

Caddy obtains and renews the HTTPS certificate automatically.

### How Caddy protects media requests

Caddy proxies video from the media server to the browser. Before each request, Caddy asks Strimi to authorize it. After you remove a friend, Caddy rejects their next Strimi media request.

The file `caddy/Caddyfile` also blocks public access to `/api/internal`. Preserve that rule if you edit the file or use a different reverse proxy.

## 3. Start Strimi and create the owner account

Replace `USER_ID` in the startup command below with your Jellyfin user ID.

### Find your user ID

In Jellyfin, open **Dashboard**, then **Users**. Select your account and copy the ID from the address bar.

If the host can reach the media server, you can also list user IDs with curl and Python 3. This reads the key from the private file and sends the header to curl on standard input.

```sh
curl -fsS -K - "$(sed -n 's/^STRIMI_MEDIA_UPSTREAM_URL=//p' .env)/Users" <<EOF | python3 -c 'import json, sys; [print(user["Id"], user["Name"]) for user in json.load(sys.stdin)]'
header = "Authorization: MediaBrowser Token=\"$(sed -n 's/^STRIMI_MEDIA_UPSTREAM_TOKEN=//p' .env)\""
EOF
```

### Create the owner account

```sh
docker compose up -d --wait &&
docker compose exec strimi /usr/local/bin/strimi-server \
  sign-in-code Owner --upstream-user USER_ID
```

Compose waits for Strimi to report `healthy` before asking for a code. If startup fails, check `docker compose logs strimi`.

Open your public address, choose **Use a code instead**, and enter the code. It works once and expires after 15 minutes. The first code creates the owner account. Add a passkey under **You**, then **Devices**.

This code grants access to the owner account. Share it only with the owner.

## 4. Verify the installation

```sh
curl -sSL -o /dev/null -w '%{http_code}\n' https://watch.example.com/
curl -sS -o /dev/null -w '%{http_code}\n' https://watch.example.com/api/internal/stream-gate
```

The first command must return `200`. The second must return `404`.

Sign in and play a title. For audio in another language, Strimi turns on English subtitles when available. For English audio, only forced signs appear. If Strimi cannot identify the audio language, subtitles stay off.

If the page loads but video does not start, check Caddy's `STRIMI_MEDIA` setting first. Caddy accepts both `http://media:8096` and `media:8096`. Keep the scheme in `STRIMI_MEDIA_UPSTREAM_URL` because Strimi needs a URL.

## Invite people

Open **You**, then **Friends**, and create an invite. Each invite works once. Choose 1, 7, or 30 days in the app. The API accepts any whole number from 1 to 30 days. The friend creates a passkey, and Strimi creates their media server account.

Each friend can use up to five counted device slots by default (synced Infuse registrations under a saved app login share one slot). Adding another counted device requires removing one first. The owner can change or remove this limit.

Remove a friend to end their Strimi sessions immediately. To cut off direct TV access, remove manually linked accounts and TV logins on the media server. If Strimi created the account, direct access can continue until removal finishes.

Signed-in friends open a shared title directly. Chat previews can show its public details (year, poster, and synopsis), while signed-out browsers go straight to sign-in. Neither reveals who shared it or whether it is in your library.

To install Strimi on a phone, open it in the browser and choose **Add to Home Screen**.

## Connect TVs

TV apps connect directly to the media server, so they need a host name that routes to it. Add this block to the end of `caddy/Caddyfile`:

```
tv.example.com {
	reverse_proxy 192.168.1.20:8096
}
```

Add `STRIMI_TV_HOST=tv.example.com` to `.env` and point the TV host name at Caddy. Replace the example upstream address with yours.

Apply the changes:

```sh
docker compose up -d
docker compose restart caddy
```

This exposes the media server's own sign-in page on the TV host name. Give every media server user a strong password.

Open **Connect** in Strimi. On compatible apps, enter the TV's six-digit Quick Connect code in Strimi. Enable Quick Connect on the media server first. For Samsung TVs made before 2021 or TVs without a compatible app, use a streaming stick.

Infuse uses a username and password. Generating or resetting credentials in Connect changes the media server password immediately, even before TV sign-in. Strimi uses the existing username. Viewing saved credentials leaves the password unchanged. Other apps using the old password may need to sign in again.

## Ratings bridge

To show a combined score, set `STRIMI_RATINGS_BRIDGE_URL` to the private bridge base URL and `STRIMI_BRIDGE_SECRET` to the shared secret. Pass both settings to the Strimi container.

Strimi sends JSON to `POST /internal/ratings/batch` with the secret in the `x-strimi-bridge-secret` header.

```json
{
  "items": [
    {
      "mediaType": "movie",
      "id": 603,
      "ended": false,
      "released": "1999-03-30"
    }
  ],
  "budgetMs": 2000
}
```

Each item has a `mediaType` of `movie` or `tv`, a numeric TMDB `id` and an `ended` flag. Strimi includes `released` when it knows the date. The time budget is in milliseconds and varies by request.

Return HTTP 200 with a JSON object keyed by media type and TMDB ID inside `ratings`.

```json
{
  "complete": true,
  "degraded": false,
  "inFlight": false,
  "ratings": {
    "movie:603": {
      "score": null,
      "metacritic": null,
      "rottenTomatoes": null
    }
  }
}
```

Send `metacritic` and `rottenTomatoes` as numbers from 0 to 100, or `null` for a missing score. The optional `score` can also be a number or `null`. Strimi calculates its own score from 65% Metacritic and 35% Rotten Tomatoes when both are present.

Include every requested title, even when both scores are `null`. A missing title makes the batch incomplete.

The three flags are optional. Set `complete` to false or `degraded` to true for a partial result. Set `inFlight` to true while lookups are unfinished. Use booleans for all three. Strimi also accepts a nonnegative whole number for `inFlight` from older bridges.

`strimi-server probe --json` checks the bridge with `{"items":[],"budgetMs":2000}`. Return the same response format with an empty `ratings` object.

## Requests

In playback-only mode, use **Tell me** on missing catalog titles for arrival alerts. **Add to Strimi** requires Seerr or built-in requests. A TMDB key alone enables catalog search. Requests submitted directly through the API can stay pending until the title arrives.

Friends can queue up to five unwatched requests at a time by default. Change this with `STRIMI_UNWATCHED_REQUEST_LIMIT`. Only the owner can see who requested each title.

### Connect existing request services

Strimi can send requests to a server that supports the Seerr API and read download progress from Radarr and Sonarr. Add the services you use under `environment` for `strimi`, and put their keys in `.env`:

```yaml
      STRIMI_REQUESTS_URL: http://192.168.1.20:5055
      STRIMI_REQUESTS_API_KEY: ${STRIMI_REQUESTS_API_KEY:?}
      STRIMI_RADARR_URL: http://192.168.1.20:7878
      STRIMI_RADARR_API_KEY: ${STRIMI_RADARR_API_KEY:?}
      STRIMI_SONARR_URL: http://192.168.1.20:8989
      STRIMI_SONARR_API_KEY: ${STRIMI_SONARR_API_KEY:?}
```

### Use built-in requests and downloads

Strimi can search configured sources, download files, import them into the library, fetch subtitles, and clean up disk space. You must connect your own sources. Strimi includes none. Only download content you have the right to access.

With built-in downloads enabled, Strimi prepares the next season after someone watches most of the current one.

You need a TMDB API key for the catalog and a private `acquire.json` file:

```sh
(umask 077; touch acquire.json)
```

```json
{
  "roots": {
    "movies_dir": "/media/movies",
    "tv_dir": "/media/tv",
    "staging_dir": "/media/staging"
  },
  "feeds": [
    {
      "id": "main",
      "name": "My feed",
      "protocol": "newznab",
      "url": "https://feed.example.com/api",
      "api_key": "YOUR_FEED_KEY"
    }
  ],
  "sabnzbd": {
    "url": "http://192.168.1.20:8080",
    "api_key": "YOUR_SABNZBD_KEY",
    "complete_dir": "/media/downloads"
  },
  "subtitles": {
    "opensubtitles_api_key": "YOUR_OPENSUBTITLES_KEY",
    "languages": ["en"]
  },
  "retention": {
    "high_pct": 0.8,
    "low_pct": 0.7,
    "execute": false
  }
}
```

- The three folders in `roots` must be separate absolute paths on one volume. Strimi and the media server must see them at the same paths.
- `complete_dir` is where SABnzbd places finished downloads, using the path visible to Strimi. It must not overlap a library folder.
- `protocol` accepts `newznab` or `torznab`. Between otherwise equal releases, the lower `priority` wins. The default is 25.
- SABnzbd needs the categories `movies` and `tv`. Set `movie_category` and `tv_category` if your categories have different names.
- Downloads use a lower speed limit during playback. `idle_speed_mbps` defaults to 50 and `streaming_speed_mbps` defaults to 35.
- Large packs wait when free space falls below 150 GiB. Set `min_free_gib` in `sabnzbd` to change this limit.
- Omit `feeds`, `sabnzbd`, or `subtitles` if you do not use them. Configure a cloud download service under `debrid`.
- Unknown fields and invalid paths stop startup. Strimi identifies the field without printing its value. For a configuration file, the message reads `Invalid STRIMI_ACQUIRE_CONFIG configuration: <field error>. See strimi-server acquire --help.`

Every field and default is defined in [config.rs]({{REPO}}/blob/main/crates/strimi-acquire/src/config.rs).

Set `STRIMI_TMDB_API_KEY` in `.env`. In `compose.yaml`, uncomment `STRIMI_ACQUIRE_CONFIG` and the two mounts for `acquire.json` and `./media`. Keep `strimi-data:/data` in place. Replace `./media` with your media folder if needed.

Give `65532:65532` read access to the private config and write access to the media folders. On a standard Linux Docker host, run `sudo chown 65532:65532 acquire.json` after editing the file. Start Strimi and check its request status.

```sh
docker compose up -d
docker compose exec strimi /usr/local/bin/strimi-server acquire status
```

You can provide the same JSON in `STRIMI_ACQUIRE_CONFIG_JSON` instead of mounting a file. Use only one of these settings. Strimi refuses to start if both are set.

## Disk cleanup

Disk cleanup starts in preview mode. Above 80% disk usage, Strimi plans deletions to get back to 70% if possible. Change these thresholds with `high_pct` and `low_pct` in `acquire.json`.

After the grace period, Strimi can remove finished and unwatched movies and seasons. A season counts as finished when everyone who started it has finished it, even if someone else never started. Favorites, pinned titles, and active playback are protected.

Strimi skips cleanup if it cannot read the complete library inventory. By default it considers these groups in order.

1. Finished seasons more than 7 days after the last playback.
2. Later seasons of an unstarted show more than 2 days after import.
3. Unwatched movies and first seasons of unstarted shows more than 10 days after import.
4. Finished movies more than 14 days after the last playback.

Review the plan before enabling deletion. Stop Strimi so only one process accesses the database:

```sh
docker compose stop strimi
docker compose run --rm --no-deps strimi retention --dry-run
docker compose up -d strimi
```

If the plan is correct, set `"execute": true` under `retention` and run `docker compose restart strimi`. This enables permanent file deletion during automatic cleanup and manual runs with `--execute`. A dry run always previews the plan.

### Pin a title

Pin titles through the private admin API. The app has no Pin button. To set up local access, generate an admin secret once in the existing private `.env` file.

```sh
test -f .env && (printf '\nSTRIMI_ADMIN_SECRET=' && openssl rand -hex 32) >> .env
```

Add `ports` to the `strimi` service and put the secret line under its existing `environment` section. Keep the port bound to loopback. This secret grants owner access.

```yaml
    ports: ["127.0.0.1:8640:8640"]
    environment:
      STRIMI_ADMIN_SECRET: ${STRIMI_ADMIN_SECRET:?}
```

Run `docker compose up -d --wait`. To pin a movie, replace `603` with its TMDB ID. Use `tv` instead of `movie` for a show.

```sh
curl -fsS -K - http://127.0.0.1:8640/api/admin/acquire/keep \
  -H 'Content-Type: application/json' -d '{"mediaType":"movie","tmdbId":603}' <<EOF
header = "X-Strimi-Admin-Secret: $(sed -n 's/^STRIMI_ADMIN_SECRET=//p' .env)"
EOF
```

To remove the pin, run this separately.

```sh
curl -fsS -K - -X DELETE http://127.0.0.1:8640/api/admin/acquire/keep/movie/603 <<EOF
header = "X-Strimi-Admin-Secret: $(sed -n 's/^STRIMI_ADMIN_SECRET=//p' .env)"
EOF
```

## Back up and restore

Stop Strimi and back up the private `strimi-data` volume (`/data`) and `.env`. Back up your media separately.

The volume holds accounts, passkeys, watch history, and encryption keys. Save the two archives below in a private location. If you use `acquire.json`, back it up separately with its ownership and permissions.

```sh
docker compose stop strimi
(umask 077; docker cp -a "$(docker compose ps -aq strimi):/data/." - > ../strimi-data.tar)
(umask 077; tar -czf ../strimi-settings.tar.gz .env compose.yaml caddy)
docker compose up -d strimi
```

To restore on a new host, start beside the archives with an empty project and a fresh volume. Restore any external media mounts first.

```sh
mkdir -m 700 strimi && cd strimi
tar -xzpf ../strimi-settings.tar.gz
docker compose create strimi
docker cp -a - "$(docker compose ps -aq strimi):/data" < ../strimi-data.tar
docker compose up -d
```

Check that `65532:65532` still owns the data and can read any private request config. Keep the same host name so existing passkeys continue to work.

## Update

Back up Strimi first, then run:

```sh
docker compose pull
docker compose up -d
```

Every build also has a unique tag, such as `sha-3dfe764`. Use a specific tag instead of `latest` to pin the version.

## Run a local demo

You need Node 22.13 or newer, the Rust toolchain in `rust-toolchain.toml`, FFmpeg, Fontconfig, and DejaVu Sans. Run these commands from the repository root.

```sh
npm ci
npm run build
cargo build --release --locked
npm run demo
```

Open the printed address. The demo generates short test videos and uses a temporary library. Stop it with Ctrl+C.

The executable is `target/release/strimi-server`, with the web app embedded. Run `target/release/strimi-server serve` to listen on `127.0.0.1:8640` with the environment settings above. It stores state in `./data` unless you set `STRIMI_DATA_DIR`.

## Troubleshooting

| Problem | What to check |
| --- | --- |
| Compose says `STRIMI_MEDIA_UPSTREAM_TOKEN` is missing | Add the key after `STRIMI_MEDIA_UPSTREAM_TOKEN=` in `.env` |
| `strimi` keeps restarting | Check `docker compose logs strimi`. Confirm that `65532:65532` owns `/data` |
| The page has no certificate | Confirm that the domain points to this machine and ports 80 and 443 are open |
| A passkey cannot be created | Open the exact HTTPS address in `STRIMI_PUBLIC_URL` |
| Titles load but video does not start | Check Caddy's `STRIMI_MEDIA` setting and confirm that both services use the same `STRIMI_GATE_SECRET` |
| A TV cannot find the server | Open `https://tv.example.com` in a browser and confirm that the media server responds |
| No request button appears | Enable built-in requests or connect Seerr. A catalog key alone only enables search |

For more help, open an issue at {{REPO}}/issues. Do not include API keys, sign-in codes, or private addresses.
