#!/bin/sh
# Run from a checkout with a local libmpv 2 and ffmpeg.
set -eu
cd "$(dirname "$0")/.."
mkdir -p artifacts
printf '1\n00:00:00,000 --> 00:00:02,500\nTest caption\n' > artifacts/check.srt
ffmpeg -nostdin -loglevel error -y -f lavfi -i testsrc2=size=320x180:rate=24 \
  -f lavfi -i sine=frequency=320:duration=3 -i artifacts/check.srt \
  -map 0:v -map 1:a -map 1:a -map 2:s -metadata:s:a:0 language=eng \
  -metadata:s:a:1 language=fra -metadata:s:s:0 language=eng \
  -t 3 -threads 1 -c:v mpeg4 -c:a pcm_s16le -c:s ass artifacts/check.mkv
STRIMI_TEST_VIDEO="$PWD/artifacts/check.mkv" blood test -k 'native playback'
