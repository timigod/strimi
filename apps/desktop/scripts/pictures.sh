#!/bin/sh
# Draw every screen offscreen at 1280 by 800, doubled. Nothing here opens an
# account or the network. The player picture is a real decoded frame. Names that end
# in "mac" stand in for the window buttons. Names that end in "small" use the smallest window.
# Draw some of them by name, or one of your own with `pictures.sh name --flags`.
set -eu
cd "$(dirname "$0")/.."
mkdir -p artifacts
all='front
sign-in --sign-in
problem --sign-in --problem
invite --sign-in --use-code
jellyfin --jellyfin
pair --pair
lost --pair --lost
servers --servers
home --home
home-tall --home --tall
library --library
search --search
requests --requests
search-empty --search --empty
home-empty --home --empty
requests-empty --requests --empty
detail --detail
film --film
player --player
tracks --player --tracks
pair-mac --pair --mac
home-mac --home --mac
library-mac --library --mac
detail-mac --detail --mac
player-mac --player --mac
pair-small --pair --mac --small
home-small --home --mac --small
requests-small --requests --mac --small
player-small --player --mac --small'
if [ ! -s artifacts/film.mkv ]; then
  ffmpeg -nostdin -loglevel error -y -loop 1 -framerate 24 -i fixtures/art/ferry-wide.jpg \
    -f lavfi -i sine=frequency=220:duration=6 \
    -vf "scale=2112:1188,crop=1920:1080:x='8*t':y=40,format=yuv420p" -t 6 \
    -metadata:s:a:0 language=eng -c:v libx264 -preset ultrafast -crf 20 -c:a aac artifacts/film.mkv
fi
case "${2:-}" in
  --*) list="$*" ;;
  *) list=$all
    if [ $# -gt 0 ]; then
      list=$(for name; do printf '%s\n' "$all" | grep -E "^$name( |\$)" || { echo "No picture named $name." >&2; exit 1; }; done)
    fi ;;
esac
# A picture that fails stops the script with its name.
printf '%s\n' "$list" | FRAMES="${FRAMES:-24}" xargs -P "${JOBS:-4}" -L 1 sh -c '
  name=$1; shift
  rm -f "artifacts/$name.png"
  artifacts/strimi --headless-render "artifacts/$name.png" --frames "$FRAMES" "$@" >/dev/null && test -s "artifacts/$name.png" ||
    { echo "Could not draw $name." >&2; exit 255; }' draw
