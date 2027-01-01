#!/bin/sh
# Draw every screen offscreen at 1280 by 800, doubled. Nothing here opens an
# account or the network. The player picture is a real decoded frame.
set -eu
cd "$(dirname "$0")/.."
mkdir -p artifacts
ffmpeg -nostdin -loglevel error -y -loop 1 -framerate 24 -i fixtures/art/ferry-wide.jpg \
  -f lavfi -i sine=frequency=220:duration=6 \
  -vf "scale=2112:1188,crop=1920:1080:x='8*t':y=40,format=yuv420p" -t 6 \
  -metadata:s:a:0 language=eng -c:v libx264 -preset ultrafast -crf 20 -c:a aac artifacts/film.mkv
draw() {
  name=$1; shift
  artifacts/strimi --headless-render "artifacts/$name.png" --frames "${FRAMES:-24}" "$@" ||
    { echo "Could not draw $name." >&2; exit 1; }
}
if [ $# -gt 0 ]; then draw "$@"; exit; fi
draw front & draw home --home & draw detail --detail & draw player --player &
wait
draw home-tall --home --tall & draw library --library & draw requests --requests & draw film --film &
wait
draw tracks --player --tracks & draw sign-in --sign-in & draw invite --sign-in --use-code & draw pair --pair &
wait
draw servers --servers & draw jellyfin --jellyfin &
wait
for name in front servers jellyfin home detail player home-tall library requests film tracks sign-in invite pair; do
  test -s "artifacts/$name.png"
done
