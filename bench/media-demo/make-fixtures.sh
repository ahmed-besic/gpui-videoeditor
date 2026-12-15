#!/bin/sh
# Generates the demo's media (gitignored): a 3 s 640x360 30 fps test clip whose frame 60
# (t = 2.0 s) is a white flash, with a 10 ms click at exactly 2.0 s in its own audio track, and a
# 3 s 330 Hz tone for music. A/V sync: in the render, the flash frame and the click must coincide.
set -eu
cd "$(dirname "$0")"
ffmpeg -v error -y \
  -f lavfi -i "testsrc2=s=640x360:r=30:d=3,drawbox=enable='eq(n\,60)':x=0:y=0:w=iw:h=ih:color=white:t=fill" \
  -f lavfi -i "aevalsrc='if(between(t\,2\,2.01)\,0.9*sin(2*PI*2000*t)\,0)':s=48000:d=3" \
  -c:v libx264 -pix_fmt yuv420p -preset veryfast -c:a aac -b:a 192k -shortest clip.mp4
ffmpeg -v error -y -f lavfi -i "sine=f=330:r=48000:d=3" -c:a pcm_s16le tone.wav
echo "wrote $(pwd)/clip.mp4 and tone.wav"
