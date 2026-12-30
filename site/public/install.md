# Install Strimi

Strimi is a self-hosted streaming app for movies and shows on a Jellyfin-compatible media server. One Rust binary serves the web app and API. This guide installs Strimi with Docker Compose and Caddy, then creates the owner account.

- Page: {{SITE}}
- Source: {{REPO}}
- Image: `{{IMAGE}}:latest`
- License: Dual-licensed under MIT and Apache 2.0.

## Before you start

You need:

- A Linux machine with Docker and Docker Compose.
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

## 1. Create the config files

```sh
mkdir -p strimi/data && cd strimi
chmod 700 data
curl -fsSLO {{REPO}}/raw/main/deploy/caddy/Caddyfile
printf 'MEDIA_KEY=\nGATE_SECRET=%s\n' "$(openssl rand -hex 32)" > .env
chmod 600 .env
```

Create an API key on the media server. In Jellyfin, open **Dashboard**, then **API Keys**. Add the key after `MEDIA_KEY=` in `.env`.

Use a server API key, not a user's access token. The API key lets Strimi report playback and keep watch history for each linked user.

`GATE_SECRET` is shared by Strimi and Caddy. It must stay private on this machine.

## 2. Create compose.yaml

Save the following as `compose.yaml`. Replace `watch.example.com` in two places and `192.168.1.20:8096` in two places.

```yaml
services:
  strimi:
    image: {{IMAGE}}:latest
    user: "1000:1000"
    environment:
      STRIMI_PUBLIC_URL: https://watch.example.com
      STRIMI_MEDIA_UPSTREAM_URL: http://192.168.1.20:8096
      STRIMI_MEDIA_UPSTREAM_TOKEN: ${MEDIA_KEY:?}
      STRIMI_GATE_SECRET: ${GATE_SECRET:?}
      STRIMI_REQUIRE_VIEWER_BINDING: "1"
    volumes: ["./data:/data"]
    restart: unless-stopped
  caddy:
    image: caddy:2
    environment:
      STRIMI_SITE: watch.example.com
      STRIMI_APP: strimi:8640
      STRIMI_MEDIA: 192.168.1.20:8096
      STRIMI_GATE_SECRET: ${GATE_SECRET:?}
    ports: ["80:80", "443:443"]
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - caddy:/data
    restart: unless-stopped
volumes:
  caddy:
```

- The `user` must own the `data` folder. Run `id -u` and `id -g`, then replace `1000:1000` if your IDs differ.
- `localhost` inside a container refers to that container. Use the host machine's address, or put the media server on the same Docker network and use its service name.
- `STRIMI_REQUIRE_VIEWER_BINDING` rejects viewers who are not linked to a media server account.

Caddy obtains and renews the HTTPS certificate automatically.

### How Caddy protects media requests

Caddy proxies video from the media server to the browser. Before each request, Caddy asks Strimi to authorize it. After access is revoked, the next media request is rejected.

The `Caddyfile` also blocks public access to `/api/internal`. Preserve that rule if you edit the file or use a different reverse proxy.

## 3. Start Strimi

```sh
docker compose up -d
docker compose ps
```

Wait for `strimi` to report `healthy`. If it does not, check `docker compose logs strimi`.

### Find your user ID

The first sign-in code creates the owner account and links it to a media server user. List the available users and their IDs with this command:

```sh
. ./.env
curl -fsS -H "Authorization: MediaBrowser Token=\"$MEDIA_KEY\"" http://192.168.1.20:8096/Users \
  | python3 -c 'import json, sys; [print(user["Id"], user["Name"]) for user in json.load(sys.stdin)]'
```

You can also open your account in the Jellyfin dashboard and copy the ID from the end of the page address.

### Create the owner account

```sh
docker compose exec strimi /usr/local/bin/strimi-server \
  sign-in-code "Your name" --upstream-user YOUR_USER_ID
```

The command prints a one-time code that expires after 15 minutes. Open `https://watch.example.com`, enter the code, and create a passkey.

This code grants access to the owner account. Share it only with the owner.

## 4. Verify the installation

```sh
curl -sSL -o /dev/null -w '%{http_code}\n' https://watch.example.com/
curl -sS -o /dev/null -w '%{http_code}\n' https://watch.example.com/api/internal/stream-gate
```

The first command must return `200`. The second must return `404`.

Sign in and play a title. If the page loads but video does not start, check Caddy's `STRIMI_MEDIA` setting first. It requires a host and port without `http://`.

## Invite people

Open **You**, then **Friends**, and create an invite. Each link works once and can expire after 1, 7, or 30 days. The friend creates a passkey, and Strimi creates their media server account.

Each friend can sign in on up to five devices by default. The owner can change or remove this limit.

To install Strimi on a phone, open it in the browser and choose **Add to Home Screen**.

## Connect TVs

TV apps connect directly to the media server, so they need a host name that routes to it. Add this block to the end of `Caddyfile`:

```
tv.example.com {
	reverse_proxy 192.168.1.20:8096
}
```

Add this line under `environment` for `strimi`:

```yaml
      STRIMI_TV_HOST: tv.example.com
```

Apply the changes:

```sh
docker compose up -d
docker compose restart caddy
```

This exposes the media server's own sign-in page on the TV host name. Give every media server user a strong password.

Open **Connect** in Strimi. Answer the TV platform questions, install the recommended app, and enter the TV's six-digit Quick Connect code. Quick Connect must be enabled on the media server.

Infuse requires a username and password. Strimi creates those credentials for the user. The first app sign-in changes that user's media server password, so other apps using the old password must sign in again.

## Requests

Choose one of three request modes. Without a request service or built-in downloads, Strimi records each request and marks it available when the title appears in the library.

### Connect existing request services

Strimi can send requests to a server that supports the Seerr API and read download progress from Radarr and Sonarr. Add the services you use under `environment` for `strimi`, and put their keys in `.env`:

```yaml
      STRIMI_REQUESTS_URL: http://192.168.1.20:5055
      STRIMI_REQUESTS_API_KEY: ${REQUESTS_KEY:?}
      STRIMI_RADARR_URL: http://192.168.1.20:7878
      STRIMI_RADARR_API_KEY: ${RADARR_KEY:?}
      STRIMI_SONARR_URL: http://192.168.1.20:8989
      STRIMI_SONARR_API_KEY: ${SONARR_KEY:?}
```

### Use built-in requests and downloads

Strimi can search configured sources, download files, import them into the library, fetch subtitles, and clean up disk space. You must connect your own sources. Strimi includes none. Only download content you have the right to access.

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
- Downloads use a lower speed limit during playback. `idle_speed_mbps` defaults to 35 and `streaming_speed_mbps` defaults to 15.
- Large packs wait when free space falls below 150 GiB. Set `min_free_gib` in `sabnzbd` to change this limit.
- Omit `feeds`, `sabnzbd`, or `subtitles` if you do not use them. Configure a cloud download service under `debrid`.
- Unknown fields and invalid paths are rejected with line and column details. Secret values are never included in error output.

Every field and default is defined in [config.rs]({{REPO}}/blob/main/crates/strimi-acquire/src/config.rs).

Add `TMDB_KEY=` and your key to `.env`. Add these settings under `environment` for `strimi`:

```yaml
      STRIMI_TMDB_API_KEY: ${TMDB_KEY:?}
      STRIMI_ACQUIRE_CONFIG: /run/secrets/acquire.json
```

Replace its `volumes` section with the following. Replace `/srv/media` with the media folder on your machine:

```yaml
    volumes:
      - ./data:/data
      - ./acquire.json:/run/secrets/acquire.json:ro
      - /srv/media:/media
```

The `user` must have write access to the media folders. Start Strimi and check its request status:

```sh
docker compose up -d
docker compose exec strimi /usr/local/bin/strimi-server acquire status
```

You can provide the same JSON in `STRIMI_ACQUIRE_CONFIG_JSON` instead of mounting a file. Use only one of these settings. Strimi refuses to start if both are set.

## Disk cleanup

Disk cleanup is configured in `acquire.json` and disabled by default. When disk usage exceeds `high_pct`, Strimi plans deletions until usage reaches `low_pct`. With the default settings, it selects titles in this order:

1. Seasons everyone has finished, after 7 days.
2. Later seasons nobody has started, after 2 days.
3. Titles nobody has started, after 10 days.
4. Movies people have finished, after 14 days.

Favorites, pinned titles, and titles currently playing are protected. Strimi removes nothing if it cannot read the complete library inventory.

Review the plan before enabling deletion. Stop Strimi so only one process accesses the database:

```sh
docker compose stop strimi
docker compose run --rm strimi retention --dry-run
docker compose start strimi
```

If the plan is correct, set `"execute": true` under `retention` and run `docker compose restart strimi`. This enables permanent file deletion during automatic cleanup and manual retention runs.

### Pin a title

A pin protects a title from cleanup. Pins currently use the private admin API. Add `ADMIN_SECRET=` to `.env` with the output of `openssl rand -hex 32`, then add these settings to `strimi`:

```yaml
    ports: ["127.0.0.1:8640:8640"]
    environment:
      STRIMI_ADMIN_SECRET: ${ADMIN_SECRET:?}
```

Put the `STRIMI_ADMIN_SECRET` line with the other settings under the existing `environment` section. Run `docker compose up -d`, then use the title's TMDB ID:

```sh
. ./.env
curl -fsS http://127.0.0.1:8640/api/admin/acquire/keep \
  -H "X-Strimi-Admin-Secret: $ADMIN_SECRET" -H 'Content-Type: application/json' \
  -d '{"mediaType": "movie", "tmdbId": 603}'
curl -fsS -X DELETE http://127.0.0.1:8640/api/admin/acquire/keep/movie/603 \
  -H "X-Strimi-Admin-Secret: $ADMIN_SECRET"
```

The first command pins the title. The second removes the pin. Use `tv` instead of `movie` for a show.

## Back up and restore

The `data` directory contains accounts, passkeys, playback positions, diary entries, and Strimi's encryption keys. It does not contain your movies or shows.

```sh
docker compose stop strimi
(umask 077; tar -czf "../strimi-$(date +%F).tar.gz" .)
docker compose start strimi
```

The archive contains private keys. Store it securely.

To restore, unpack the archive into an empty folder and start Strimi:

```sh
mkdir strimi && tar -xzpf strimi-2027-01-31.tar.gz -C strimi
cd strimi && docker compose up -d
```

Keep the same host name so existing passkeys continue to work.

## Update

Back up Strimi first, then run:

```sh
docker compose pull
docker compose up -d
```

Every build also has a unique tag, such as `sha-3dfe764`. Use a specific tag instead of `latest` to pin the version.

## Run without Docker

You need Node 22.12 or newer, Rust, and FFmpeg.

```sh
git clone {{REPO}} strimi-source && cd strimi-source
npm ci
npm run build
cargo build --release
```

The executable is `target/release/strimi-server`, with the web app embedded. Run `strimi-server serve` to listen on `127.0.0.1:8640` with the same environment settings used above. Strimi stores its state in `./data` unless you set `STRIMI_DATA_DIR`. Every secret can be read from a file by adding `_FILE` to the setting name.

To try Strimi with sample titles before installing it, run `npm run demo`.

## Troubleshooting

| Problem | What to check |
| --- | --- |
| Compose says `MEDIA_KEY` is missing | Add the key after `MEDIA_KEY=` in `.env` |
| `strimi` keeps restarting | Check `docker compose logs strimi`. The `data` folder may belong to another user |
| The page has no certificate | Confirm that the domain points to this machine and ports 80 and 443 are open |
| A passkey cannot be created | Open the exact HTTPS address in `STRIMI_PUBLIC_URL` |
| Titles load but video does not start | Check Caddy's `STRIMI_MEDIA` setting and confirm that both services use the same `GATE_SECRET` |
| A TV cannot find the server | Open `https://tv.example.com` in a browser and confirm that the media server responds |
| No request button appears | Check `STRIMI_TMDB_API_KEY`, or the address and key for your request service |

For more help, open an issue at {{REPO}}/issues. Do not include API keys, sign-in codes, or private addresses.
