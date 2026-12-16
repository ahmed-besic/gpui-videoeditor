#!/bin/sh
# Renders the long benchmark (bench/long.tsx, 102 s) and prints the wall time.
# Scenes only import from their own folder, so the templates are copied next to it.
set -eu
cd "$(dirname "$0")/.."
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cp -R templates/explainer templates/product-launch templates/data-story bench/long.tsx "$dir"/
time ./target/release/gve render "$dir/long.tsx" -o "${1:-/tmp/gve-long.mp4}"
