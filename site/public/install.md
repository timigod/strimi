# Install Strimi

Strimi is a web app and a server in one small program. It plays the films and shows on a media server you already run, for you and the people you invite.

These steps are for a person or a coding agent. They end with a sign-in code for the owner.

- Page: {{SITE}}
- Source: {{REPO}}
- Image: `{{IMAGE}}:latest`
- License: MIT or Apache 2.0

## Before you start

You need:

- A Linux machine with Docker and Docker Compose.
- A media server that speaks the Jellyfin API. Strimi was checked against Jellyfin 12.4.
- A domain name that points to the machine, with ports 80 and 443 open. Passkeys need HTTPS.

If you are an agent, ask for these first and wait for the answers:

1. Where is the media server? An address such as `http://192.168.1.20:8096`.
2. Which address will people use? A host name such as `watch.example.com`.
3. Will TVs connect too? They need a second host name, such as `tv.example.com`.
4. Should Strimi take care of requests, downloads and disk cleanup? If so, which services does the owner already use?
5. Who is the owner on the media server?

Then keep to these rules:

- Let the owner type keys into the files. Do not print them, and do not put them on a command line.
- Leave disk cleanup off until the owner has read the plan and said yes.
- If something already uses port 80 or 443, stop and ask.

Choose the public host name with care. Passkeys belong to it. If it changes, everybody needs a new passkey.

## 1. Make a folder

```sh
mkdir -p strimi/data && cd strimi
chmod 700 data
curl -fsSLO {{REPO}}/raw/main/deploy/caddy/Caddyfile
printf 'MEDIA_KEY=\nGATE_SECRET=%s\n' "$(openssl rand -hex 32)" > .env
chmod 600 .env
```

Make an API key on the media server. In Jellyfin it is under Dashboard, then API Keys. Open `.env` and put the key after `MEDIA_KEY=`.

Use an API key, not somebody's own token. With an API key, Strimi can keep each person's place in their own account.

`GATE_SECRET` is shared by Strimi and Caddy. It never leaves the machine.

## 2. Write compose.yaml

Save this as `compose.yaml`. Change `watch.example.com` in two places and `192.168.1.20:8096` in two places.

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

- `user` has to own the `data` folder. Run `id -u` and `id -g`, and use those numbers if they are not 1000.
- `localhost` inside a container is the container itself. Use the address of the machine, or put the media server on the same Docker network and use its service name.
- `STRIMI_REQUIRE_VIEWER_BINDING` refuses anybody who is not linked to a user of the media server.

Caddy gets the HTTPS certificate by itself.

### What Caddy does with the video

Video goes straight from the media server to the browser. Caddy asks Strimi about every single request first, and Strimi says yes or no. When you take access back, the next request is refused.

The `Caddyfile` also keeps `/api/internal` off the public address. Keep that part if you change the file or use another proxy.

## 3. Start it

```sh
docker compose up -d
docker compose ps
```

Within a minute, `strimi` should say `healthy`. If it does not, read `docker compose logs strimi`.

### Find your user ID

The first sign-in code makes the owner. It needs the ID you have on the media server. This lists everybody:

```sh
. ./.env
curl -fsS -H "Authorization: MediaBrowser Token=\"$MEDIA_KEY\"" http://192.168.1.20:8096/Users \
  | python3 -c 'import json, sys; [print(user["Id"], user["Name"]) for user in json.load(sys.stdin)]'
```

You can also open your user in the Jellyfin dashboard. The ID is at the end of the page address.

### Make the owner

```sh
docker compose exec strimi /usr/local/bin/strimi-server \
  sign-in-code "Your name" --upstream-user YOUR_USER_ID
```

It prints a code that works once, for 15 minutes. Open `https://watch.example.com`, enter the code, and add a passkey.

The code is a key to the owner's account. Give it to the owner and nobody else.

## 4. Check that it works

```sh
curl -sSL -o /dev/null -w '%{http_code}\n' https://watch.example.com/
curl -sS -o /dev/null -w '%{http_code}\n' https://watch.example.com/api/internal/stream-gate
```

The first has to say `200`. The second has to say `404`.

Then sign in and play something. If the page works and the video does not, `STRIMI_MEDIA` for Caddy is the first thing to look at. It takes a host and a port, without `http://`.

## Invite people

Open You, then Friends, then invite somebody. The link works once, for 1, 7 or 30 days. They join with a passkey, and Strimi makes them a user on the media server.

A friend can be signed in on five devices. The owner can lift that limit for anybody.

To put Strimi on a phone, open it in the browser and add it to the Home Screen.

## Connect TVs

A TV runs an app that talks to the media server itself. It needs a host name that leads there. Add this to the end of `Caddyfile`:

```
tv.example.com {
	reverse_proxy 192.168.1.20:8096
}
```

Add this line under `environment` of `strimi`:

```yaml
      STRIMI_TV_HOST: tv.example.com
```

Then start both again:

```sh
docker compose up -d
docker compose restart caddy
```

This puts the media server's own sign-in page on that name. Give every user there a strong password.

Open Connect in Strimi. It asks what is on the TV, names the app to install, and takes the six digits the TV shows. For that, Quick Connect has to be on in the media server.

Infuse asks for a name and a password. Strimi makes a sign-in for that. The first time, it changes that person's password on the media server, so apps that used the old one have to sign in again.

## Requests

There are three ways. Without any of them, a request is a wish. It comes true when the title appears in the library.

### Use the services you already have

Strimi can send requests to a server that speaks the Seerr API, and read progress from Radarr and Sonarr. Add the ones you have under `environment` of `strimi`, and put their keys in `.env`:

```yaml
      STRIMI_REQUESTS_URL: http://192.168.1.20:5055
      STRIMI_REQUESTS_API_KEY: ${REQUESTS_KEY:?}
      STRIMI_RADARR_URL: http://192.168.1.20:7878
      STRIMI_RADARR_API_KEY: ${RADARR_KEY:?}
      STRIMI_SONARR_URL: http://192.168.1.20:8989
      STRIMI_SONARR_API_KEY: ${SONARR_KEY:?}
```

### Let Strimi do it

Strimi can search, download, sort files into the library, fetch subtitles and clean up. You bring your own sources. It comes with none. Only get what you have the right to.

It needs two things: a TMDB API key for the catalog, and a private file called `acquire.json`.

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

- The three folders in `roots` have to be separate full paths on one volume. Strimi and the media server have to see them under the same paths.
- `complete_dir` is where SABnzbd puts finished downloads, as Strimi sees it. It must not be inside a library folder.
- `protocol` is `newznab` or `torznab`. A smaller `priority` wins between two equal releases. It is 25 unless you set it.
- SABnzbd needs the categories `movies` and `tv`. Set `movie_category` and `tv_category` if yours have other names.
- Downloads slow down while somebody watches. `idle_speed_mbps` is 35 and `streaming_speed_mbps` is 15 unless you set them.
- Large packs wait while less than 150 GiB is free. Set `min_free_gib` in `sabnzbd` to change that.
- Leave out `feeds`, `sabnzbd` or `subtitles` if you do not use them. A cloud download service goes under `debrid`.
- A name Strimi does not know is an error, and so is a broken path. It says which line, and never repeats a key.

Every field and its default is in [config.rs]({{REPO}}/blob/main/crates/strimi-acquire/src/config.rs).

Put `TMDB_KEY=` and your key in `.env`. Add this under `environment` of `strimi`:

```yaml
      STRIMI_TMDB_API_KEY: ${TMDB_KEY:?}
      STRIMI_ACQUIRE_CONFIG: /run/secrets/acquire.json
```

Change its `volumes` to this. `/srv/media` is where the files are on your machine.

```yaml
    volumes:
      - ./data:/data
      - ./acquire.json:/run/secrets/acquire.json:ro
      - /srv/media:/media
```

The number in `user` has to be able to write to the media folders. Then start it and look:

```sh
docker compose up -d
docker compose exec strimi /usr/local/bin/strimi-server acquire status
```

You can pass the same settings as text in `STRIMI_ACQUIRE_CONFIG_JSON`. Use one or the other. Strimi refuses to start with both.

## Disk cleanup

Cleanup is part of `acquire.json` and off until you turn it on. Above `high_pct` it plans what to remove, and it stops at `low_pct`. It goes in this order:

1. Seasons everybody has finished, after 7 days.
2. Later seasons nobody has started, after 2 days.
3. Titles nobody has started, after 10 days.
4. Films people have finished, after 14 days.

Favorites, pinned titles and anything playing are left alone. If Strimi cannot read the whole library, it removes nothing.

Read the plan first. Only one program may use the database at a time, so Strimi stops for a moment:

```sh
docker compose stop strimi
docker compose run --rm strimi retention --dry-run
docker compose start strimi
```

When the plan is right, set `"execute": true` under `retention` and run `docker compose restart strimi`. From then on, files are really deleted.

### Pin a title

A pin keeps a title for good. Pins are set through a private address for now. Add `ADMIN_SECRET=` to `.env` with the output of `openssl rand -hex 32`, and add this to `strimi`:

```yaml
    ports: ["127.0.0.1:8640:8640"]
    environment:
      STRIMI_ADMIN_SECRET: ${ADMIN_SECRET:?}
```

Put the second line with the other settings under the `environment` that is already there. After `docker compose up -d`, use the number the title has on TMDB:

```sh
. ./.env
curl -fsS http://127.0.0.1:8640/api/admin/acquire/keep \
  -H "X-Strimi-Admin-Secret: $ADMIN_SECRET" -H 'Content-Type: application/json' \
  -d '{"mediaType": "movie", "tmdbId": 603}'
curl -fsS -X DELETE http://127.0.0.1:8640/api/admin/acquire/keep/movie/603 \
  -H "X-Strimi-Admin-Secret: $ADMIN_SECRET"
```

The first sets the pin and the second takes it off. Use `tv` in place of `movie` for a show.

## Back up and restore

Everything Strimi knows is in `data`: people, passkeys, places, the diary and its own keys. Your films are not in it.

```sh
docker compose stop strimi
(umask 077; tar -czf "../strimi-$(date +%F).tar.gz" .)
docker compose start strimi
```

The file holds your keys too. Keep it somewhere private.

To restore, unpack it into an empty folder and start it:

```sh
mkdir strimi && tar -xzpf strimi-2027-01-31.tar.gz -C strimi
cd strimi && docker compose up -d
```

Keep the same host name, or the passkeys will not work.

## Update

Make a backup first. Then:

```sh
docker compose pull
docker compose up -d
```

Every build also has a tag of its own, such as `sha-3dfe764`. Use one in place of `latest` to stay on it.

## Run it without Docker

You need Node 22.12 or newer, Rust and ffmpeg.

```sh
git clone {{REPO}} strimi-source && cd strimi-source
npm ci
npm run build
cargo build --release
```

The program is `target/release/strimi-server`, with the web app inside. `strimi-server serve` starts it on `127.0.0.1:8640` with the same settings as above. It keeps its state in `./data` unless you set `STRIMI_DATA_DIR`. Every secret can come from a file: add `_FILE` to the name of the setting.

To look around first, `npm run demo` starts it with made-up titles.

## When something is wrong

| What you see | Look at |
| --- | --- |
| Compose says `MEDIA_KEY` is missing | `.env` has to have the key after `MEDIA_KEY=` |
| `strimi` keeps restarting | `docker compose logs strimi`. Often `data` belongs to another user |
| The page has no certificate | The domain has to point here, with ports 80 and 443 open |
| A passkey cannot be made | Open the exact address in `STRIMI_PUBLIC_URL`, with HTTPS |
| Titles show, but the video does not start | `STRIMI_MEDIA` for Caddy, and the same `GATE_SECRET` on both |
| A TV cannot find the server | Open `https://tv.example.com` in a browser. The media server should answer |
| No request button | `STRIMI_TMDB_API_KEY`, or the address and key of your request server |

Still stuck? Open an issue at {{REPO}}/issues. Leave out keys, codes and addresses.
