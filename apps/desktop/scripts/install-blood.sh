#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
version=$(node -p "require('./blood-toolchain.json').version")
case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) platform=linux-x86_64 ;;
  Linux-aarch64) platform=linux-arm64 ;;
  Darwin-arm64) platform=macos-arm64 ;;
  *) echo "No Unix release for this platform." >&2; exit 1 ;;
esac
archive=blood-$version-$platform.tar.gz
pin=$(node -p "require('./blood-toolchain.json').sha256['$archive']")
dest="$HOME/.local/share/blood/$version"
mkdir -p "$(dirname "$dest")"
tmp=$(mktemp -d "$dest.tmp.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
base="https://github.com/anomalyco/blood/releases/download/v$version"
for f in SHA256SUMS.txt "$archive"; do
  curl --proto '=https' --proto-redir '=https' -fsSL "$base/$f" -o "$f"
done
grep -Fx "$pin  $archive" SHA256SUMS.txt > expected
if command -v sha256sum >/dev/null; then
  sha256sum -c expected
else
  shasum -a 256 -c expected
fi
mkdir release
tar -xzf "$archive" -C release
chmod -R go-w release
if [ -e "$dest" ]; then
  cmp release/blood "$dest/blood"
else
  mv release "$dest"
fi
"$dest/blood" --version
printf 'Add %s to PATH.\n' "$dest"
