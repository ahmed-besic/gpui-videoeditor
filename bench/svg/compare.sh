#!/usr/bin/env bash
# SVG bench (#81): renders both variants REPS times (default 3), alternating, to raw frames
# (no encoder competing for the CPU), and prints a Markdown table of medians per frame, startup
# (scene load, GPU setup) left out.
#   bench/svg/compare.sh [gve binary, default target/release/gve] [reps]
# SVGs draw as GPU paths on hardware GPUs and as resvg rasters on software ones (#82);
# GVE_SVG_GPU=1 or 0 in the environment forces either.
set -euo pipefail
cd "$(dirname "$0")/../.."
gve=${1:-target/release/gve} reps=${2:-3}
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
for rep in $(seq "$reps"); do
  for variant in transformed rewritten; do
    "$gve" render "bench/svg/$variant.tsx" --format raw -o /dev/null --json > "$out/$variant-$rep.json"
  done
done
python3 - "$out" "$reps" <<'PY'
import json, statistics, sys
out, reps = sys.argv[1], int(sys.argv[2])
runs = {v: [json.load(open(f"{out}/{v}-{r}.json")) for r in range(1, reps + 1)] for v in ("transformed", "rewritten")}

def med(v, get):
    return statistics.median(get(run) for run in runs[v])

def ms(key):
    return lambda run: run["ms_per_frame"].get(key, 0)

svg_parts = ["svg_parse", "svg_rasterize", "svg_convert", "svg_upload", "svg_build", "svg_paint"]
rows = [
    ("js", ms("js")),
    ("layout + paint", ms("layout_paint")),
    ("· SVG parse", ms("svg_parse")),
    ("· SVG rasterize (resvg)", ms("svg_rasterize")),
    ("· SVG pixel conversion (#25)", ms("svg_convert")),
    ("· SVG texture upload (CPU side)", ms("svg_upload")),
    ("· SVG as paths: build from the tree (GVE_SVG_GPU)", ms("svg_build")),
    ("· SVG as paths: paint, binning into tiles (GVE_SVG_GPU)", ms("svg_paint")),
    ("· rest: build, layout, paint", lambda r: r["ms_per_frame"]["layout_paint"] - sum(ms(k)(r) for k in svg_parts)),
    ("GPU wait: upload, compositing, readback (not hidden behind the next frame's CPU work)", ms("gpu_readback")),
    ("output copy + write", lambda r: r["ms_per_frame"]["convert"] + r["ms_per_frame"]["pipe_write"]),
    # Steady state: wall time / frames would add scene load and GPU setup.
    ("total of the stages above (excludes startup)", lambda r: sum(r["ms_per_frame"][k] for k in ("js", "layout_paint", "gpu_readback", "convert", "pipe_write"))),
]
first = runs["transformed"][0]
print(f"{first['gpu']}, {first['width']}x{first['height']}, {first['frames']} frames, median of {reps} runs\n")
print("| ms per frame | transformed (a) | rewritten (b) |")
print("|---|---:|---:|")
for name, get in rows:
    print(f"| {name} | {med('transformed', get):.2f} | {med('rewritten', get):.2f} |")
def per_frame(v, key):
    return med(v, lambda r: r["svg"].get(key, 0) / r["frames"])
def cache(v):
    return f"{per_frame(v, 'parses'):.2f} / {per_frame(v, 'lookups'):.2f}"
def rasters(v):
    return f"{per_frame(v, 'rasters'):.2f} / {per_frame(v, 'raster_lookups'):.2f}"
print(f"| SVG parses / lookups per frame | {cache('transformed')} | {cache('rewritten')} |")
print(f"| SVG rasters / lookups per frame | {rasters('transformed')} | {rasters('rewritten')} |")
print(f"| SVGs drawn as paths per frame | {per_frame('transformed', 'gpu_draws'):.2f} | {per_frame('rewritten', 'gpu_draws'):.2f} |")
print(f"| megapixels rasterized per frame | {per_frame('transformed', 'raster_megapixels'):.2f} | {per_frame('rewritten', 'raster_megapixels'):.2f} |")
print(f"| peak RSS (MB) | {med('transformed', lambda r: r['peak_rss_mb'] or 0):.0f} | {med('rewritten', lambda r: r['peak_rss_mb'] or 0):.0f} |")
PY
