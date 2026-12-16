#!/usr/bin/env bash
# GVE vs HyperFrames, the matrix in docs/hyperframes-comparison.md. Run from anywhere:
#   HF="$HOME/hf-bench/node_modules/.bin/hyperframes" bench/hf-compare.sh 5 | tee out/hf-compare/results.txt
# ONLY=scene (or explainer) runs one scene.
# REPS (default 5) interleaved repetitions after one unmeasured warm-up round. Each round runs every
# config on both scenes, alternating GVE and HyperFrames. Needs a release build, ffmpeg, an idle
# machine, and HyperFrames' Chrome downloaded (`hyperframes browser ensure`).
set -euo pipefail
cd "$(dirname "$0")/.."
reps=${1:-5}
HF=${HF:-npx --yes hyperframes@0.10.46}
read -r -a hf <<< "$HF"
export HYPERFRAMES_NO_TELEMETRY=1
cmp bench/scene.js bench/hyperframes/scene.js
gve=$PWD/target/release/gve
out=$PWD/out/hf-compare
best=3 # HyperFrames' fastest --workers on this 5-core VM (sweep in the doc)
mkdir -p "$out"

# name  gve-scene  hyperframes-project
scenes=("scene bench/scene.tsx bench/hyperframes" "explainer templates/explainer/scene.tsx bench/hyperframes-explainer")

round() { # $1 = label prefix ("warm" or "rN"); measure.sh prints one line per run
  for entry in "${scenes[@]}"; do
    read -r name src proj <<< "$entry"
    [[ -n ${ONLY:-} && $name != "$ONLY" ]] && continue
    m() { bench/measure.sh "$name-$1-$2" "${@:3}"; }
    hfm() { local label=$1; shift; (cd "$proj" && ../measure.sh "$name-$label-$round_label" "${hf[@]}" render --quiet "$@"); }
    round_label=$1
    rm -rf "$out/$name-gve-png" "$out/$name-hf-png"; mkdir -p "$out/$name-gve-png"
    # (a) defaults: GVE standard (superfast CRF 21) vs HyperFrames looks (faster CRF 16), auto workers.
    m gve-default "$1" "$gve" render "$src" -o "$out/$name-gve-default.mp4"
    hfm hf-default -o "$out/$name-hf-default.mp4"
    # (a) matched x264: preset fast, CRF 18, yuv420p on both.
    m gve-fast18 "$1" "$gve" render "$src" --quality high -o "$out/$name-gve-fast18.mp4"
    hfm hf-fast18-w$best --quality high --crf 18 --workers "$best" -o "$out/$name-hf-fast18.mp4"
    # (b) render-only: lossless PNG frames, no video encode.
    m gve-png "$1" "$gve" render "$src" --format png-seq -o "$out/$name-gve-png/f-%05d.png"
    hfm hf-png-w$best --format png-sequence --workers "$best" -o "$out/$name-hf-png"
    # Best speed per tool: GVE's single pipeline with no encode at all; HyperFrames' default at its best worker count.
    m gve-raw "$1" "$gve" render "$src" --format raw -o /dev/null
    hfm hf-default-w$best --workers "$best" -o "$out/$name-hf-default-w$best.mp4"
  done
}

round warm > /dev/null
for rep in $(seq "$reps"); do round "r$rep"; done
