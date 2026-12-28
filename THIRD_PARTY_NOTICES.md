# Third-party notices

Strimi is licensed under MIT or Apache-2.0, at your choice. It includes and
refers to the work below, which keeps its own terms.

Two longer lists are generated when Strimi is built:

- `third-party-notices.txt`, served by the app and linked from the You page:
  this file, plus the licence text of every JavaScript package in the app.
- `RUST-THIRD-PARTY-NOTICES.txt`, in the container image: the licence text of
  every Rust crate in the program.

## Styled subtitle renderer

`/wasm/jassub-worker.wasm` and `/wasm/jassub-worker.js` are unmodified files
from the [jassub](https://github.com/ThaUnknown/jassub) 2.5.40 package. They
are loaded only when somebody turns on styled subtitles. The WebAssembly file
contains:

| Library | Licence |
| --- | --- |
| [libass](https://github.com/libass/libass) | ISC, with NTP parts |
| [FriBidi](https://github.com/fribidi/fribidi) | LGPL-2.1-or-later |
| [FreeType](https://freetype.org) | FreeType License (FTL) |
| [HarfBuzz](https://github.com/harfbuzz/harfbuzz) | MIT |
| jassub, and other small parts | MIT, Zlib, BSL-1.0 |

Portions of this software are copyright The FreeType Project
(https://freetype.org). All rights reserved.

The full texts are in `licenses/LGPL-2.1.txt` and `licenses/FTL.txt`. The
source and build steps are in the jassub repository, which includes the
libraries as submodules.

### Replacing the renderer

You may change the LGPL parts and run your own build. Put it here:

    <data directory>/web-overrides/wasm/jassub-worker.wasm

Strimi serves that file in place of the built-in one, with no rebuild. Your
build has to match the jassub 2.5.40 JavaScript. To change both, build the web
app yourself and start Strimi with `--web-dir`.

### What Strimi changes around it

The jassub JavaScript in the app is built with two of its dependencies
replaced by files in `apps/web/src/theatre`:

- `lfa-ponyfill` looks up fonts on the internet. `no-remote-fonts.ts` never
  does.
- `rvfc-polyfill` is licensed under GPL-3.0. `native-frames.ts` uses the
  browser's own video frame callbacks, so no GPL code is in the app.

## Liberation Sans

`/wasm/liberation-sans.woff2` is the fallback font for styled subtitles, as
shipped with jassub. Digitized data copyright (c) 2010 Google Corporation.
Copyright (c) 2012 Red Hat, Inc. SIL Open Font License 1.1, in
`licenses/OFL-1.1.txt`.

## TMDB

Not used yet. This is the notice that will apply when titles and artwork from
TMDB arrive:

> This product uses the TMDB API but is not endorsed or certified by TMDB.

## TRaSH Guides

Not used yet. When quality profiles based on the
[TRaSH Guides](https://github.com/TRaSH-Guides/Guides) are included, their MIT
licence and copyright notice will be reproduced here.
