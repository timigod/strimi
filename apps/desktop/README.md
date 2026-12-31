# Strimi Desktop

A native desktop spike for Apple Silicon Macs and x86_64 Linux. Open a local video,
select a folder, connect to a Strimi server or sign in to Jellyfin directly.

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
Xcode Command Line Tools 16.3 or newer and the system curl SDK.

## Linux verification environment

The host supplied XCB and GTK 3. Clang, libmpv, wgpu-native and the Wayland,
xkbcommon, FreeType, HarfBuzz, Fontconfig, XCB RandR and curl development
packages were missing from the system installation. The verification build used
Clang 20.1.2 and Ubuntu libmpv2 0.37.0-1ubuntu4 with headers under the Blood
prefix, and wgpu-native v29.0.1.1 under ~/.local/wgpu-native. The standalone
mpv executable is absent and is never invoked. No native binaries are checked in.
The host has no accessible render node. Mesa lavapipe renders the Blood UI.
For playback the Linux output tries Vulkan first, then X11 software output.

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
artifacts/strimi --headless-render artifacts/front.png --frames 1
artifacts/strimi --headless-render artifacts/home.png --frames 1 --home
artifacts/strimi --headless-render artifacts/player.png --frames 1 --player --sample
```

The last three tests in the Blood suite require fixtures. The scripts above
activate them individually. The first creates a three-second test pattern with
two audio tracks and ASS captions using ffmpeg. The second serves it on loopback
as a direct library. The third runs the real Strimi binary against the repository
media fixture. It needs the root build and `node bench/fixtures/generate.mjs`
from the repository root first. Set `STRIMI_BINARY` to an absolute path to use a
different local build. The disposable account and media server are removed on exit.
The separate browser check uses the repository's Playwright installation to
verify one approval per code in Chromium and WebKit at 390 by 844 pixels.

The PNG mode uses fixture library data, no account, and no personal database.
With `--sample` the video image is a real decoded frame from that test pattern.
The headless renderer needs a Vulkan driver on Linux. Mesa lavapipe works without a display.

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
- The player loads a separately installed libmpv client ABI 2 at runtime.
  No media engine or codec library is distributed here. Linux uses libmpv.so.2.
  Apple Silicon uses /opt/homebrew/lib/libmpv.2.dylib or the application rpath.
  Verify redistribution terms separately before packaging any native library.
- Interactive playback uses a separate gpu-next video window. Linux asks for
  Vulkan and VA-API. macOS requests VideoToolbox. The Blood shell uses Metal
  on macOS. libmpv selects its own Mac output context. The spike does not
  force a Metal video context. Space pauses, arrows skip ten seconds, A and S
  open track lists, F toggles video full screen, N advances and Escape closes
  a track list or stops playback in the HUD.
- The offscreen path uses mpv_render_context with the software API, RGB0
  converted to opaque RGBA, and Window.upload_image. This is a test path only.
  The Linux external-texture hook in 0.0.29 returns zero. Window.bind_external
  on macOS accepts a Metal texture, pixel buffer or surface using MacUnsafeHost.
  A View.surface slot reports a rectangle. It does not create a video player.
  Verify frame lifetime, color mapping and synchronization before replacing the
  native video window with an embedded surface.
- Hardware decoding, HDR, Dolby Vision, lossless audio output and subtitle
  fidelity depend on the installed engine, content, display and audio device.
  Check these with real media on both platforms. Server calls currently run
  synchronously, so slow networks can stall the shell. File drag and drop and
  syncing track choices across devices are outside the working spike.
