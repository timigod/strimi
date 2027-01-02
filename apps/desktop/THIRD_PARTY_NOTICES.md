# Strimi Desktop media libraries

The macOS package includes the libraries listed in
`Contents/Resources/BundledLibraries.txt`. Each library keeps its own copyright
and licence. Strimi's MIT or Apache-2.0 licence covers Strimi's own code.

## mpv and libmpv

Copyright the mpv contributors and upstream authors. See the
[mpv source and copyright notices](https://github.com/mpv-player/mpv/blob/master/Copyright).
mpv normally uses GPL version 2 or later. A build excluding GPL components can
use LGPL version 2.1 or later, subject to its dependencies. The
[Homebrew mpv formula](https://formulae.brew.sh/formula/mpv) declares both
GPL-2.0-or-later and LGPL-2.1-or-later. Check the exact build before use.

## FFmpeg

Copyright the FFmpeg developers and upstream authors. See
[FFmpeg licensing and sources](https://ffmpeg.org/legal.html).
FFmpeg normally uses LGPL version 2.1 or later. Optional components and build
flags can change this to GPL or version 3 terms. The
[Homebrew FFmpeg formula](https://formulae.brew.sh/formula/ffmpeg) declares
GPL-3.0-or-later. A build with `--enable-nonfree` cannot be redistributed.

## Before distributing a package

The repository excludes GPL, LGPL and AGPL dependencies. Keep the Homebrew
package for local testing. Do not publish it under the current policy. Signing
and notarization do not grant redistribution rights.

For a release, identify each actual library, version, source revision, patch and
build configuration, including codecs and other transitive dependencies. Review
the combined work's licence compatibility. Include all required copyright
notices, licence texts and corresponding source with build scripts, or a source
offer where the applicable licence permits one. Preserve users' rights to
modify and relink or replace LGPL libraries and provide any required installation
information. Check codec patent obligations for the destination territories.

This summary and the file list alone do not satisfy those obligations.
See the [GPL v2](https://www.gnu.org/licenses/old-licenses/gpl-2.0.html),
[LGPL v2.1](https://www.gnu.org/licenses/old-licenses/lgpl-2.1.html) and
[GPL v3](https://www.gnu.org/licenses/gpl-3.0.html) texts.
