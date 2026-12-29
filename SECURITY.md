# Security

[Report a vulnerability privately through GitHub Security Advisories](https://github.com/timigod/strimi/security/advisories/new). Include the version or image digest, the steps to reproduce it and what someone could see or change. Leave out API keys, cookies, sign-in codes and signed stream URLs. Keep the details out of public issues.

## What the browser receives

Strimi keeps the media server address and API key on the server. It rewrites playlists and signs an expiring URL for each resource in a playback session. The permission to play is called a lease.

Strimi checks the signature, expiry, lease, session and account on every request. Signing out or revoking access blocks the next request. A lease lapses after 90 seconds without renewal. Treat signed URLs as private. A player can use one without sending a cookie while the lease is live.

## What the proxy must do

Use the [example Caddyfile](deploy/caddy/Caddyfile). Publish only Caddy's ports. Keep Strimi's port and all of `/api/internal` off the public network.

- Caddy uses `forward_auth` to ask `GET /api/internal/stream-gate` about each segment, preview and font. Only an approval lets Caddy fetch it with the upstream path and credentials Strimi supplies. Never cache that decision. Playlists and subtitles go through Strimi.
- Strip incoming `X-Strimi-Gate-Secret`, `X-Strimi-Admin-Secret`, `X-Geo-*` and `CF-IPCountry` before proxying public requests to the app. Discard client-supplied gate results before calling the gate. Trust location headers only if your proxy sets them itself.
- Protect `STRIMI_GATE_SECRET` like a sign-in key. It also authorizes viewer handoffs. A service with `STRIMI_ADMIN_SECRET` has owner access. Leave it unset unless you need a private admin service.

## Accounts and files

Set `STRIMI_PUBLIC_URL` to the HTTPS address people use before anyone creates a passkey. Strimi checks the browser origin against it and uses the host name as the passkey's relying party ID. Changing the host can lock people out. Keep demo mode off.

Protect the data volume, private configuration and backups. They contain keys and account records. Playback needs no media mount. Native imports need write access. Review the cleanup plan before enabling automatic deletion.
