# Strimi Desktop

A native app for Apple Silicon Macs and x86_64 Linux. Sign in to Strimi with
your phone or connect to Jellyfin directly. Films play inside the app window
from the original file on the server.

## Quick Start

From the repository root, run `cd apps/desktop`, then follow the steps for your
platform. Both need Node.js 22.13 or newer, curl, tar and either sha256sum or
shasum. The installer verifies Blood 0.0.29 against the pinned SHA-256 hash
and installs it under your home directory.

### macOS (Apple Silicon)

On macOS 15 or newer, install Xcode Command Line Tools 16.3 or newer and Homebrew.

```sh
brew install mpv
scripts/install-blood.sh
export PATH="$HOME/.local/share/blood/0.0.29:$PATH"
blood pkg fetch
blood build
scripts/package-macos.sh
```

Open `artifacts/macos/Strimi.app`. The disk image is `artifacts/macos/Strimi.dmg`.

**Local testing only.** The repository's licence policy rules out publishing
the app or disk image built with Homebrew `mpv`. See the
[third-party notices](THIRD_PARTY_NOTICES.md).

### Linux (x86_64)

Use Clang 19 or newer, a Vulkan driver and
[wgpu-native v29.0.1.1](https://github.com/gfx-rs/wgpu-native/releases/tag/v29.0.1.1)
installed under `/usr/local`. Install the development packages for curl, Wayland,
xkbcommon, XCB, FreeType, HarfBuzz and Fontconfig. Playback needs `libmpv.so.2`
and the Jellyfin password prompt needs GTK 3.
See [Linux dependencies](#linux-dependencies) for package names.

```sh
scripts/install-blood.sh
export PATH="$HOME/.local/share/blood/0.0.29:$PATH"
blood pkg fetch
mkdir -p artifacts
blood build -o artifacts/strimi
./artifacts/strimi
```

## Linux dependencies

On Ubuntu, the development packages are `libcurl4-openssl-dev`, `libwayland-dev`,
`libxkbcommon-dev`, `libxcb1-dev`, `libxcb-randr0-dev`, `libxcb-render0-dev`,
`libxcb-shm0-dev`, `libfreetype-dev`, `libharfbuzz-dev` and `libfontconfig-dev`.
Install `libmpv2` for playback.

Blood clears `CPATH`. If you install wgpu-native outside `/usr/local`, set
`BLOOD_CC` to a Clang wrapper in that installation's `bin` directory and put
the headers under `include/webgpu`. See the
[upstream Linux instructions](https://github.com/anomalyco/blood/blob/v0.0.29/pkg/ui/README.md)
and the [Linux build in CI](../../.github/workflows/desktop-blood.yml).

## Run and check

```sh
mkdir -p artifacts
blood test
blood build -o artifacts/strimi
artifacts/strimi
scripts/check-playback.sh
node scripts/check-jellyfin.mjs
node scripts/check-server.mjs
node scripts/check-approval.mjs
node scripts/check-package-macos.mjs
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
verify manual and prefilled approval in Chromium and WebKit at 390 by 844 pixels.
The packaging check uses simulated Mac tools to test dependency cycles, missing
libraries, external paths, signing order and notarization without submitting anything.

`scripts/pictures.sh` draws every screen at 1280 by 800, doubled, into `artifacts`.
It reads `fixtures/art`, and never an account, the network or the personal database.
The player picture is a real decoded frame, handed over the way the live window gets
it. Name screens to draw only those, as in `scripts/pictures.sh pair home-mac`.
`JOBS` sets how many are drawn at once. Names ending in `mac` show stand-ins for
the Mac window buttons, and names ending in `small` use the smallest window.
Linux needs a Vulkan driver. Mesa lavapipe works without a display.

## Package for a Mac

```sh
scripts/package-macos.sh
scripts/package-macos.sh --no-dmg
scripts/package-macos.sh --sign "Developer ID Application: Name (TEAM)" --notarize-profile strimi
```

Run on an Apple Silicon Mac with the build tools above. The default produces
`artifacts/macos/Strimi.app` and `Strimi.dmg` with an ad hoc app signature.
The installed app needs neither Homebrew nor a separate mpv installation.
The target macOS version defaults to the build Mac's major version.

The script copies libmpv, FFmpeg and their non-system dylibs to
`Contents/Frameworks`. It rewrites their paths and checks the executable and
every library with `otool -L`. Missing libraries, conflicting names and remaining
external dependencies stop packaging. It signs the dependencies first, then the
app. A Developer ID identity enables the hardened runtime and timestamps.
The optional profile must already exist in Keychain for `notarytool`. With it,
the script submits the app and, if built, the disk image to Apple and staples
each ticket. Without it, nothing is submitted.

**Local testing only.** The [third-party notices](THIRD_PARTY_NOTICES.md)
explain why the standard Homebrew build cannot be published under the current
repository licence policy. The root licence check covers the lock files and web
build. It does not check native libraries or grant distribution rights.

## Connections

On first launch, enter the server address and choose **Continue**. Use HTTPS for
remote servers. The window shows six digits. In Strimi on your phone tap
**Connect**, choose **Computer**, then **Strimi Desktop**, type the digits and tap
**Sign in this device**. The desktop never opens a browser by itself.

If you are signed in to Strimi in a browser on the same computer, choose
**Use a browser on this computer**. The approval page opens with the digits filled
in. Check that they match before choosing **Approve sign-in**. Opening the link
never grants access. A dropped connection keeps the code and the app asks again.

For an invite or recovery code, choose **Use an invite or recovery code**.
**Sign in** sends that code to `POST /api/session`.

Choose **Connect to Jellyfin directly** to enter a server address and username,
then continue to the password prompt. Saved servers appear on the next launch.
Choose **Switch server** in the library to return to that list, forget a server
or add another.

The browser shortcut accepts HTTPS and local HTTP on localhost, loopback, private or
link-local IP addresses. The old `/api/auth/device/approve/browser` URL still works.
Approval expires after two minutes.
Restarting the server clears pending approvals. The desktop gets a normal session
that can be removed under You, Devices. Forget attempts remote sign-out first,
then removes the saved server and its cached titles even if offline.

Strimi playback sends `directPlay: true` to `POST /api/watch/leases` and uses
only the resulting signed `directUrl`.
Requires a Strimi server with desktop direct-play support.
No playlist fallback is used. Each new range goes through the existing lease
gate. Revoking a lease blocks the next request. Bytes already delivered or in
flight cannot be recalled. Jellyfin receives its own authorization header and
static stream requests. Direct server accounts and Strimi cookies are separate.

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
- The player uses libmpv client ABI 2. Linux loads the system libmpv.so.2 when
  a film starts. macOS uses the linked library, bundled for packaged builds.
- Films play in the app window. libmpv draws each frame on its own thread and never
  opens a window. On a Mac it draws into an IOSurface that Metal shows without a
  copy. If that fails, or `STRIMI_VIDEO_OUTPUT=software` is set, frames are copied
  instead. Linux always copies, because the external texture hook in 0.0.29 does
  nothing there. Copied frames stop at 1920 pixels wide and scale to the window.
- On a Mac the window buttons sit in the app's own 60 point bar, level with the
  navigation, and leave with the player controls. Full screen gives their space back.
- The Strimi mark is filled pixel by pixel at the exact scale of the screen and made
  again when the window moves to another one.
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
  software output, which does not map HDR colours. Track choices do not sync across devices.

## Linux verification environment

The host supplied XCB and GTK 3. Clang, libmpv, wgpu-native and the Wayland,
xkbcommon, FreeType, HarfBuzz, Fontconfig, XCB RandR and curl development
packages were missing from the system installation. The verification build used
Clang 20.1.2 and Ubuntu libmpv2 0.37.0-1ubuntu4 with headers under the Blood
prefix, and wgpu-native v29.0.1.1 under ~/.local/wgpu-native. The standalone
mpv executable is absent and is never invoked. No native binaries are checked in.
The host has no accessible render node. Mesa lavapipe renders the whole window.

These paths are specific to the verification host. The Blood installer does
not install this compiler wrapper or the native libraries.

```sh
export BLOOD_CC="$HOME/.local/share/blood/0.0.29/native/usr/bin/strimi-clang"
export LD_LIBRARY_PATH="$HOME/.local/share/blood/0.0.29/native/usr/lib/x86_64-linux-gnu:$HOME/.local/wgpu-native/lib"
```
