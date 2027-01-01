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
ffmpeg -nostdin -loglevel error -y -f lavfi -i color=c=black:s=640x360:r=24 -i artifacts/check.srt \
  -map 0 -map 1 -map 1 -t 3 -threads 1 -c:v mpeg4 -c:s:0 ass -c:s:1 srt artifacts/margins.mkv
STRIMI_TEST_CAPTIONS="$PWD/artifacts/margins.mkv" STRIMI_TEST_VIDEO="$PWD/artifacts/check.mkv" blood test -k 'native playback'
if [ "$(uname -s)" = Linux ]; then
  cc -o artifacts/check-locale scripts/check-locale.c -ldl -pthread
  LC_ALL=en_US.UTF-8 LANG=en_US.UTF-8 artifacts/check-locale "$PWD/artifacts/check.mkv" 2>artifacts/locale.log ||
    { cat artifacts/locale.log >&2; exit 1; }
  if grep -F 'Non-C locale detected' artifacts/locale.log; then exit 1; fi
fi
