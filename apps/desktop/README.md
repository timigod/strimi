# Strimi Desktop

A native app for Apple Silicon Macs and x86_64 Linux. Open a local video, choose a
folder, connect to a Strimi server or sign in to Jellyfin directly. Films play inside
the app window, from the original file.

## Build

Run from this directory. The installer needs the repository's Node runtime, curl,
tar and either sha256sum or shasum. It checks the published hash against the
checked-in hash before extracting. It never writes to a system directory.

```sh
scripts/install-blood.sh
export PATH="$HOME/.local/share/blood/0.0.29:$PATH"
mkdir -p artifacts
blood pkg fetch
```

On the Linux verification host, these settings select the local compiler and
shared libraries. The installer itself only installs the Blood release.

```sh
export BLOOD_CC="$HOME/.local/share/blood/0.0.29/native/usr/bin/strimi-clang"
export LD_LIBRARY_PATH="$HOME/.local/share/blood/0.0.29/native/usr/lib/x86_64-linux-gnu:$HOME/.local/wgpu-native/lib"
```

For a standard Linux installation use Clang 19 or newer, libcurl4-openssl-dev,
libwayland-dev, libxkbcommon-dev, libxcb1-dev, libxcb-randr0-dev,
libxcb-render0-dev, libxcb-shm0-dev, libfreetype-dev, libharfbuzz-dev and libfontconfig-dev.
Use Vulkan with wgpu-native v29.0.1.1. Blood clears CPATH. For a local wgpu
install place the Clang wrapper in the same prefix's bin, with the headers under
include/webgpu. See the [upstream Linux instructions](https://github.com/anomalyco/blood/blob/v0.0.29/pkg/ui/README.md).
GTK 3 supplies optional Linux file and password dialogs. The path field and
command-line file argument work without GTK. macOS uses AppKit and needs
Xcode Command Line Tools 16.3 or newer, the system curl SDK and `brew install mpv`.

## Linux verification environment

The host supplied XCB and GTK 3. Clang, libmpv, wgpu-native and the Wayland,
xkbcommon, FreeType, HarfBuzz, Fontconfig, XCB RandR and curl development
packages were missing from the system installation. The verification build used
Clang 20.1.2 and Ubuntu libmpv2 0.37.0-1ubuntu4 with headers under the Blood
prefix, and wgpu-native v29.0.1.1 under ~/.local/wgpu-native. The standalone
mpv executable is absent and is never invoked. No native binaries are checked in.
The host has no accessible render node. Mesa lavapipe renders the whole window.

## Run and check

```sh
blood test
blood build -o artifacts/strimi
artifacts/strimi
artifacts/strimi "/path/to/movie.mkv"
scripts/check-playback.sh
node scripts/check-jellyfin.mjs
node scripts/check-server.mjs
node scripts/check-approval.mjs
scripts/pictures.sh
```

Four tests in the Blood suite need fixtures. The scripts above turn them on. The
first creates a three-second test pattern with two audio tracks and ASS captions
using ffmpeg. It checks seeking and tracks, then opens, resizes, seeks and closes
the player three times through the same frame path the window uses. The second
serves it on loopback as a direct library. The third runs the real Strimi binary against the repository
media fixture. It needs the root build and `node bench/fixtures/generate.mjs`
from the repository root first. Set `STRIMI_BINARY` to an absolute path to use a
different local build. The disposable account and media server are removed on exit.
The separate browser check uses the repository's Playwright installation to
verify one approval per code in Chromium and WebKit at 390 by 844 pixels.

`scripts/pictures.sh` draws every screen at 1280 by 800, doubled, into `artifacts`.
It reads `fixtures/art`, and never an account, the network or the personal database.
The player picture is a real decoded frame, handed over the way the live window gets
it. Draw one screen with `scripts/pictures.sh home --home`. Linux needs a Vulkan
driver. Mesa lavapipe works without a display.

## Package for a Mac

```sh
scripts/package-macos.sh
scripts/package-macos.sh --sign "Developer ID Application: Name (TEAM)"
```

Run this on an Apple Silicon Mac. It builds `artifacts/macos/Strimi.app` and
`Strimi.dmg`. Without an identity the app is signed for the Mac that built it. A
Developer ID build still needs notarizing before other Macs open it freely. The app
links to the copy of libmpv that Homebrew installs, so each Mac needs
`brew install mpv`.

## Connections

Use HTTPS for remote servers. Explicit HTTP supports trusted local setups only.
The one-time code goes to `POST /api/session`. For pairing, visit
`/api/auth/device/approve/browser` on the same server in a signed-in browser
and enter the six digits from the desktop. Approval expires after two minutes.
Restarting the server clears pending approvals. The desktop gets a normal session
that can be removed under You, Devices. Forget attempts remote sign-out first,
then removes the saved server and its cached titles even if offline.

Strimi playback sends `directPlay: true` to `POST /api/watch/leases` and uses
only the resulting signed `directUrl`. Older servers without that field need the
server change on this branch. No playlist fallback is used. Each new range goes
through the existing lease gate. Revoking a lease blocks the next request. Bytes
already delivered or in flight cannot be recalled. Jellyfin receives its own
authorization header and static stream requests. Direct server accounts and
Strimi cookies are separate. Local files never use either server.

## Implementation boundaries

- The release archive contains the compiler, precompiled std and guides. The
  package lock pins the official sources under the v0.0.29 tag. JSON is
  `std.json`. The image package is a separate codec library. The UI consumes
  decoded pixels directly. HTTP uses libcurl with certificate verification,
  no redirect following and bounded responses. The tagged HTTP package needs a
  TLS backend and its pure Blood TLS implementation is marked unaudited.
- `bsqlite` stores one login per server address, cached item names and local
  positions. The private directory is ~/.strimi-desktop (0700), the file is
  library.db (0600). Tokens are protected by OS permissions, without encryption.
  Passwords are used only for authentication. No signed media URL is cached.
- A local extern service needs an Ffi symbol allowlist. Each Blood byte slice
  becomes a pointer and length. The shim copies strings before calling C APIs.
  The UI dependency also requires the live resize callback grant. ui.app is
  a separate package. The main loop handles effects between Runner turns.
- The player uses a separately installed libmpv client ABI 2. No media engine or
  codec library is distributed here. Linux loads libmpv.so.2 when a film starts.
  Apple Silicon links to the copy from Homebrew and does not start without it.
  Verify redistribution terms separately before packaging any native library.
- Films play in the app window. libmpv draws each frame on its own thread and never
  opens a window. On a Mac it draws into an IOSurface that Metal shows without a
  copy. If that fails, or `STRIMI_VIDEO_OUTPUT=software` is set, frames are copied
  instead. Linux always copies, because the external texture hook in 0.0.29 does
  nothing there. Copied frames stop at 1920 pixels wide and scale to the window.
- Space pauses, left and right skip ten seconds, up and down change the volume, M
  mutes, A and S open the track lists, F toggles full screen, N plays the next
  episode and Escape steps back out. The controls leave after three quiet seconds.
- Linux has no single interface typeface, so the app carries Archivo under the SIL
  Open Font License. A Mac uses its own system typeface.
- Requests, artwork and progress reports run on five worker threads: one that keeps
  playback calls in order, two for pages and two for artwork. The window is woken
  when an answer arrives. Answers for a page or film already left are dropped, and
  a lease that arrives late is revoked.
- Artwork is scaled to the size on screen and kept in ~/.strimi-desktop/art, in
  files named by hash. Forgetting a server removes its artwork.
- Hardware decoding, HDR, Dolby Vision, lossless audio output and subtitle
  fidelity depend on the installed engine, content, display and audio device.
  Check these with real media on both platforms. Linux shows HDR films through the
  software output, which does not map HDR colours. Dropping a file on the window
  works on a Mac only. Track choices do not sync across devices.
