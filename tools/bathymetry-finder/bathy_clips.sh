#!/bin/sh
# bathymetry-finder: extract 10s clips at 5 fps from the source video.
# Usage: bathy_clips.sh <start_seconds> [<start_seconds>...]
#   video: /tmp/np-src.mp4 (downloaded from GCliBiTBKGc via
#          `uvx yt-dlp --js-runtimes node --remote-components ejs:github`)
#   out:   /tmp/np-clips/clip-<t>-NN.jpg (50 frames each, 0.2s steps)
# The video is 532s long; times must satisfy t+10 <= 532.
set -e
mkdir -p /tmp/np-clips
for t in "$@"; do
  ffmpeg -loglevel error -ss "$t" -t 10 -i /tmp/np-src.mp4 \
    -vf "fps=5,scale=1280:720" -q:v 2 -strict unofficial \
    "/tmp/np-clips/clip-${t}-%02d.jpg"
  echo "clip-${t}: $(ls /tmp/np-clips/clip-${t}-* | wc -l) frames"
done
