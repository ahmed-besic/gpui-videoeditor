#!/usr/bin/env bash
# Runs the M0 benchmark matrix REPS times (default 3), interleaved, from the repo root.
# Expects `cargo build --release` done and bench/hyperframes/scene.js == bench/scene.js.
set -euo pipefail
cd "$(dirname "$0")/.."
reps=${1:-3}
cmp bench/scene.js bench/hyperframes/scene.js
mkdir -p out
gve=$PWD/target/release/gve
hf=(npx --yes hyperframes@0.10.46 render --quiet)
for rep in $(seq "$reps"); do
  bench/measure.sh "gve-w1-r$rep" "$gve" render bench/scene.js -o out/gve-w1.mp4
  bench/measure.sh "gve-w4-r$rep" "$gve" render bench/scene.js -o out/gve-w4.mp4 --workers 4
  (cd bench/hyperframes && ../measure.sh "hf-default-r$rep" "${hf[@]}" -o ../../out/hf-default.mp4)
  (cd bench/hyperframes && ../measure.sh "hf-w1-r$rep" "${hf[@]}" --workers 1 -o ../../out/hf-w1.mp4)
  (cd bench/hyperframes && ../measure.sh "hf-w4-r$rep" "${hf[@]}" --workers 4 -o ../../out/hf-w4.mp4)
done
