# M0 results: GVE spike vs HyperFrames

Date: 2026-12-15. Machine: this Linux VM, 5 cores, 8 GB RAM, no display, GPU = llvmpipe
(LLVM 22.1.2, the only Vulkan device per `vulkaninfo --summary`). GPUI vendored at
zed-industries/gpui@ae352876787d, unmodified. Toolchain 1.100.0. HyperFrames 0.10.46 with its own
chrome-headless-shell 158.0.8127.107.

## What was measured

The same scene, `bench/scene.js` (1920x1080, 30 fps, 10 s, 300 frames): dark background, 12 cards
(rounded, background color, opacity and position animate), a 120 px title (color and position
animate), 20 lines of 26 px text (color and x animate), one 5-point star path rotating 36 deg/s.

- GVE runs `bench/scene.js` in QuickJS and draws it with GPUI's wgpu headless renderer.
- HyperFrames runs `bench/hyperframes/index.html`, which imports a copy of the same `scene.js` and
  mirrors each `frame(t)` tree onto the DOM in an `hf-seek` listener (HyperFrames' documented
  plain-JS seek protocol). The DOM is built once; each seek only updates styles.

Both outputs: 1920x1080, yuv420p, 30 fps, 300 frames, 10.000 s (checked with `ffprobe -count_frames`).

## Results (warm runs, 3 repetitions each, interleaved; median shown)

Wall time is the whole command, start to exit. CPU is user+sys summed over every descendant
process (sampled from `/proc/<pid>/stat`). Memory is the peak, over 100 ms samples, of the sum
over every descendant process (walked by parent pid; HyperFrames starts Chrome in its own session).
PSS splits shared pages between processes, so it is the honest total; RSS sum double counts shared
pages (it is what `/usr/bin/time -v` style per-process numbers would add up to).

| Config | Wall (s) [3 runs] | Throughput | CPU (s) | Peak PSS sum | Peak RSS sum | Procs |
|---|---|---|---|---|---|---|
| GVE `--workers 1` | **6.88** [6.79, 6.88, 7.01] | 43.6 fps | 26.2 | **777 MB** | 790 MB | 2 |
| GVE `--workers 4` | 7.03 [6.93, 7.03, 7.25] | 42.7 fps | 30.2 | 2629 MB | 3009 MB | 9 |
| HyperFrames default (auto = 2 workers) | 14.26 [13.90, 14.26, 15.56] | 21.0 fps | 39.0 | 1074 MB | 1919 MB | 15 |
| HyperFrames `--workers 1` | 17.99 [17.92, 17.99, 18.34] | 16.7 fps | 36.5 | 896 MB | 1306 MB | 10 |
| HyperFrames `--workers 4` | 12.07 [11.97, 12.07, 12.62] | 24.9 fps | 38.6 | 1414 MB | 3135 MB | 25 |

Raw per-run lines: `out/bench-results.txt` (local, git-ignored). `/usr/bin/time -v` on one GVE
`--workers 1` run agreed with the sampler: 6.36 s wall, 24.3 + 1.8 s CPU, max single-process RSS
719 MB (that is ffmpeg, see below).

Comparisons (medians): GVE w1 is 2.1x faster than HyperFrames default and 1.75x faster than
HyperFrames' fastest config (w4), using 72% of HyperFrames default's PSS (777 vs 1074 MB) and 33%
less CPU time (26.2 vs 39.0 s).

### Encoder settings differ (this does not favor GVE)

- GVE (as specified): `ffmpeg -f rawvideo -pix_fmt bgra ... -c:v libx264 -pix_fmt yuv420p`, i.e.
  x264 defaults: preset medium, CRF 23. Output 2.6 MB.
- HyperFrames (captured from `ps` during a render): Chrome screenshots as MJPEG piped into
  `ffmpeg ... -c:v libx264 -preset faster -threads 5 -crf 16 -bf 0 -x264-params aq-mode=3:...`.
  Output 12.6 MB.

Encode-only cost of the GVE output, measured by decoding `out/gve-w1.mp4` to raw BGRA and piping it
into a second ffmpeg (decode alone: 0.93 s wall):

| x264 settings | Wall | CPU | Max RSS |
|---|---|---|---|
| GVE's (medium, CRF 23) | 4.95 s | 18.6 s | 810 MB |
| HyperFrames' (faster, CRF 16, bf 0) | 3.39 s | 11.9 s | 620 MB |

So GVE pays for the more expensive encoder preset; HyperFrames' settings would be cheaper.

### Where GVE's time and memory go

Per-frame cost inside the `gve` process, `--workers 1`, 3 runs (printed by `gve render` on stderr):

| Stage | ms / frame |
|---|---|
| JS: `frame(t)` in QuickJS + `JSON.stringify` + serde parse | 0.52 to 0.57 |
| GPUI layout + paint (`window.draw`, builds the Scene) | 0.47 to 0.54 |
| GPU render + readback (`capture_screenshot`: llvmpipe raster, copy to buffer, map, unpad) | 15.5 to 16.3 |
| Pipe write to ffmpeg (time blocked; this is encoder backpressure) | 3.95 to 4.00 |

- Render and readback can't be split without patching GPUI: `render_scene_to_image` does both in
  one call. By code reading, each frame is rendered on the GPU once: `window.draw` doesn't present
  in the headless test window; only `render_to_image` renders.
- Process split during a w1 render (`ps`): `gve` 150 MB RSS at ~1.3 cores; `ffmpeg` 658 MB RSS at
  ~2.7 cores. `gve frame` alone (one frame, no ffmpeg): 0.16 s wall, 149 MB max RSS.
- The x264 encoder is about 70% of GVE's CPU (18.6 of 26.2 s) and about 80% of its memory.

### Why `--workers 4` doesn't help here

`--workers 1` already uses ~3.8 of 5 cores (26.2 CPU-s in 6.88 s): llvmpipe threads plus x264's
threads. Four workers just split the same CPU, and each worker brings its own x264 (~600 MB), so
memory goes 3.4x for no speedup. I also tried `LP_NUM_THREADS=1` and `2` with 4 workers (one run
each, not in the table): 6.67 s and 6.92 s, no change. With `LP_NUM_THREADS=1` and 1 worker: 8.40 s
(gpu+readback rose to 20.5 ms/frame), so llvmpipe's threading does help a single worker.

## Determinism

- `gve frame bench/scene.js --t T` run twice in separate processes, for T = 0, 2.5, 5 and 9.9:
  PNGs byte-identical (`cmp`) at every T.
- `gve render` run twice: `--workers 1` MP4s byte-identical; `--workers 4` MP4s byte-identical.
- Not verified: serial vs parallel raw-frame equality. There is no lossless/raw output mode in M0,
  and w1 vs w4 MP4s differ by construction (frame 150 is a P-frame in w1 and the first, I-frame of
  segment 3 in w4). Frame 150 PSNR, w1 vs w4: 39.0 dB. Raw `gve frame --t 5` vs frame 150 decoded
  from the w1 MP4: 42.8 dB (x264 loss only).

## Frames for visual comparison (`bench/out/`)

- `gve-w1-frame150.png`, `gve-w4-frame150.png`, `hf-default-frame150.png`: frame 150 (t = 5 s)
  extracted from each MP4 with `ffmpeg -vf "select=eq(n\,150)"`.
- `gve-frame-t5.png`: the same frame straight from `gve frame` (no encode).

GVE vs HyperFrames frame 150: PSNR 23.5 dB. Same layout, colors and star angle; differences are text
rasterization (FreeType/swash vs Skia) and a ~1 px vertical text offset.

## Problems hit and workarounds

1. **Output came out 3840x2160.** GPUI's headless test window defaults to a 2x scale factor. Fixed
   with `cx.simulate_window_scale_factor_change(window, 1.0)` after opening the window.
2. **`HeadlessAppContext` needs `gpui/test-support`** (as the plan expected). GVE depends on `gpui`
   with `default-features = false, features = ["test-support"]` and on `gpui_renderer_wgpu` with
   `headless-renderer`. It builds `WgpuHeadlessRenderer` and
   `CosmicTextSystem::new_without_system_fonts` directly, so `gpui_platform` isn't needed. Fonts are
   IBM Plex Sans Regular and SemiBold, embedded from `vendor/gpui/assets/fonts`; system fonts are
   never loaded.
3. **Mesa prints `TU: error: ... freedreno ... failed to open device /dev/dri/renderD128
   (VK_ERROR_INCOMPATIBLE_DRIVER)`** on every start. That's the Vulkan loader probing the Turnip ICD
   against the virtio GPU node. It's harmless: llvmpipe is selected and renders correctly. Left as is.
4. **HyperFrames silently rendered a blank video when `scene.js` was a symlink.** It treats the
   target as a script outside the project, drops it (a warning in the log, exit 0, 24 KB of black
   frames). `bench/hyperframes/scene.js` is now a copy; `bench/run.sh` refuses to run if the copy
   differs from `bench/scene.js`.
5. **HyperFrames lint: `missing_timeline_registry`.** Without a GSAP timeline, the root needs
   `data-no-timeline`, or every render waits 45 s for one. Added. `npx hyperframes check` is then
   clean except a `text_below_floor` warning (26 px lines), which doesn't affect rendering.
6. **First memory sampler undercounted HyperFrames.** Its Chrome processes run in their own
   sessions, so session-based sampling saw 4 processes and 734 MB. `bench/measure.sh` now walks the
   parent-pid tree (15 processes, 1919 MB RSS / 1074 MB PSS).
7. **`hyperframes check` leaves a daemon running** (`warmCheck.js` plus a headless Chrome, alive
   for 300 s). Killed before benchmarking so it didn't compete for CPU.
8. **`/tmp` is a 4 GB tmpfs**, too small to dump 300 raw 1080p frames (2.5 GB) for an encode-only
   test. Measured encode cost with a decode-to-encode pipe instead.
9. **The first GVE render after building took 10.4 s** (cold page cache for the 200 MB binary with
   debuginfo, first llvmpipe use). Warm runs: 6.4 to 7.0 s. All table numbers are warm, for both
   tools.

## Not done / open

- Render vs readback split inside the ~15.5 ms (needs a GPUI patch, or wgpu timestamp queries via
  `bench-support`).
- Serial-vs-parallel raw equality (needs a lossless or raw output mode).
- Readback allocates a new buffer and an 8 MB `Vec` per frame (known; a planned GPUI patch).
- No automated tests; M0 is a spike.

## Commands

```sh
# Build (one target dir, 4 jobs)
CARGO_BUILD_JOBS=4 cargo build --release

# One frame, and the determinism check
./target/release/gve frame bench/scene.js --t 5 -o /tmp/d1.png
./target/release/gve frame bench/scene.js --t 5 -o /tmp/d2.png
cmp /tmp/d1.png /tmp/d2.png

# Renders (per-frame timing summary on stderr)
./target/release/gve render bench/scene.js -o out/gve-w1.mp4
./target/release/gve render bench/scene.js -o out/gve-w4.mp4 --workers 4
./target/release/gve render bench/scene.js -o out/part.mp4 --range 0..150

# HyperFrames
(cd bench/hyperframes && npx --yes hyperframes@0.10.46 check --json)
(cd bench/hyperframes && npx --yes hyperframes@0.10.46 render -o ../../out/hf-default.mp4)
(cd bench/hyperframes && npx --yes hyperframes@0.10.46 render --workers 1 -o ../../out/hf-w1.mp4)
(cd bench/hyperframes && npx --yes hyperframes@0.10.46 render --workers 4 -o ../../out/hf-w4.mp4)

# Full measured matrix, 3 interleaved repetitions (wall, CPU, peak RSS/PSS over the process tree)
bench/run.sh 3 | tee out/bench-results.txt

# Encode-only cost
ffmpeg -v error -i out/gve-w1.mp4 -f rawvideo -pix_fmt bgra - | /usr/bin/time -v \
  ffmpeg -v error -y -f rawvideo -pix_fmt bgra -s 1920x1080 -r 30 -i - -c:v libx264 -pix_fmt yuv420p /tmp/enc.mp4
ffmpeg -v error -i out/gve-w1.mp4 -f rawvideo -pix_fmt bgra - | /usr/bin/time -v \
  ffmpeg -v error -y -f rawvideo -pix_fmt bgra -s 1920x1080 -r 30 -i - -c:v libx264 -preset faster -crf 16 -bf 0 -pix_fmt yuv420p /tmp/enc.mp4

# Frame 150 for visual comparison, and PSNR
for n in gve-w1 gve-w4 hf-default; do
  ffmpeg -v error -y -i out/$n.mp4 -vf "select=eq(n\,150)" -frames:v 1 bench/out/$n-frame150.png
done
ffmpeg -i bench/out/gve-w1-frame150.png -i bench/out/hf-default-frame150.png -lavfi psnr -f null -
```
