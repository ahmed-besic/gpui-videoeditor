# GVE vs HyperFrames: the final benchmark

Date: 2026-12-16. GVE at `e4d6740` (branch `gve-v1`) vs HyperFrames 0.10.46 (npm `latest`). Both render
the same two videos on the same idle 5-core VM, with matched encoder settings where they can be
matched, 5 interleaved runs per config, medians reported.

## Headline

Wall time, start to exit (median of 5). CPU is user+sys over the whole process tree. Memory is peak
PSS summed over the process tree. Lower is better everywhere.

| | `bench/scene` (10 s, 300 frames) | `explainer` (19 s, 570 frames) |
|---|---|---|
| **GVE, default** (`superfast` CRF 21) | **4.52 s** · 14.9 CPU-s · 408 MB | **12.80 s** · 47.0 CPU-s · 431 MB |
| HyperFrames, default (`looks`: `faster` CRF 16, auto = 2 workers) | 14.43 s · 42.8 CPU-s · 1,027 MB | 29.73 s · 101.5 CPU-s · 1,019 MB |
| HyperFrames, fastest (`--workers 3`) | 12.92 s · 43.2 CPU-s · 1,189 MB | 26.38 s · 101.2 CPU-s · 1,231 MB |
| **GVE, matched x264** (`fast` CRF 18) | **6.66 s** · 25.9 CPU-s · 635 MB | **17.01 s** · 69.7 CPU-s · 611 MB |
| HyperFrames, matched x264 (`fast` CRF 18, `--workers 3`) | 14.60 s · 49.6 CPU-s · 1,248 MB | 28.71 s · 113.1 CPU-s · 1,301 MB |
| GVE, render only (raw frames, no encode) | 3.42 s · 8.9 CPU-s · 178 MB | 10.30 s · 35.7 CPU-s · 197 MB |
| **GVE, PNG sequence** | 7.55 s · 32.0 CPU-s · 359 MB | **31.80 s** · 145.4 CPU-s · 409 MB |
| HyperFrames, PNG sequence (`--workers 3`) | 9.65 s · 23.0 CPU-s · 741 MB | **28.22 s** · 82.5 CPU-s · 846 MB |
| One frame at t=5 (`gve frame` / `hyperframes snapshot`) | 0.20 s vs 2.26 s | 0.28 s vs 2.67 s |
| Check step (`gve check` / `hyperframes check`, uncached) | 0.04 s vs 4.18 s | 0.12 s vs 6.04 s |
| Install footprint | 37 MB binary | 549 MB (Node + package + Chrome) |

**Verdict.** On this machine GVE renders the same video **2.3x to 3.2x faster than HyperFrames'
default, 2.1x to 2.9x faster than its fastest setting, and 1.7x to 2.2x faster with identical x264
settings**, using 35 to 62% of HyperFrames' CPU-seconds and 40 to 51% of its memory. An agent waits
**about 10x less** for one frame and **50x to 100x less** for the check step. The one place GVE
loses: **PNG-sequence export**, where GVE spends 1.8x HyperFrames' CPU and is 13% slower on the explainer, because GVE
encodes PNGs in a single ffmpeg process while HyperFrames' three Chrome workers encode them in
parallel. Output quality against each tool's own lossless frames is within 0.9 dB PSNR either way at
matched settings (HyperFrames' default buys 1.5 dB more on the text-heavy scene with a 1.9x larger file).
Everything here is software rendering (llvmpipe and Chrome's software GL); see the caveats.

## Setup

| | |
|---|---|
| Machine | Linux VM, Intel Core i5-9500 @ 3.00 GHz, 5 cores, 8 GB RAM, no display |
| GPU | none: Mesa 26.2.4 llvmpipe (LLVM 22.1.2, 256 bits) for GVE; Chrome's software GL for HyperFrames (its render summary says `beginframe capture · software gpu`) |
| GVE | `e4d6740`, `scripts/cargo-gate build --release`, rustc 1.100.0 |
| HyperFrames | 0.10.46 (current npm `latest`), installed with `npm install --prefix ~/hf-bench hyperframes@0.10.46` and run as `~/hf-bench/node_modules/.bin/hyperframes`, so `npx` resolution (+0.5 s per call, measured below) isn't in the render numbers |
| Chrome | chrome-headless-shell 158.0.8127.107 (Chrome for Testing), downloaded by `hyperframes browser ensure` |
| GSAP | 3.15.0, served by HyperFrames from its vendored copy |
| Node | 24.21.0 |
| ffmpeg | 8.0.1-3ubuntu2, libx264 0.165.3222 (both tools use this one) |
| Telemetry | `HYPERFRAMES_NO_TELEMETRY=1` on every HyperFrames call |

## Making it fair

### Same content

1. **`bench/scene`** (the M0 scene: 12 animated cards, a 120 px title, 20 lines of 26 px text, a
   rotating star). GVE renders `bench/scene.tsx`; HyperFrames renders `bench/hyperframes/`, which
   imports a byte-identical copy of `bench/scene.js` and mirrors each `frame(t)` tree onto the DOM on
   HyperFrames' `hf-seek` event (unchanged since M0). One fix to the HyperFrames side: it used
   `white-space: pre`, so `"01  the quick…"` kept its double space, while GVE collapses spaces like a
   browser does. It now uses `white-space: nowrap`; the scene rows were re-measured after the fix.
2. **`templates/explainer`** (19 s, 1080p, 30 fps), ported by hand to HTML/CSS/GSAP in
   `bench/hyperframes-explainer/index.html`: the panning grid background with a drifting gradient,
   a title card, a slide transition, three icon cards that rise in, a slide transition, a bar chart
   whose bars grow with count-up labels, a crossfade, kinetic outro text, karaoke captions from the
   same word timings, and a progress bar. Same fonts (IBM Plex Sans 400/600/700, Lilex 400), same
   Tailwind v4 colors (as `oklch`), same layout values, same scene windows (Title 0 to 3.8 s, Points
   3.2 to 11.4, Chart 10.8 to 15, Outro 14.4 to 19), same easings (GVE `Easing.out(cubic)` is GSAP
   `power2.out`; `inOut(cubic)` is `power2.inOut`; `inOut(quad)` is `power1.inOut`; the gradient
   angle `160 + 12 sin(t/4)` is three exact `sine.out`/`sine.inOut`/`sine.in` segments).
   **No feature had to be dropped or simplified on either side.** Differences are HyperFrames idioms
   that draw the same pixels:
   - The grid pans with a GSAP `modifiers` wrap instead of GVE's `t * 12 % 80`.
   - The progress bar uses `scaleX` instead of `width` (it has no rounded corners, so the pixels match).
   - Bar labels ride the bar with `y` instead of `top` (HyperFrames' lint rejects `top` tweens). The
     bars themselves still tween `height`, so their rounded tops stay round, as in GVE.
   - Count-up labels are a GSAP `innerText` tween with `snap: 1`; karaoke highlights are `tl.set` calls.
   - One file with one timeline. HyperFrames' lint suggests one sub-composition per scene (12
     warnings, no errors); `hyperframes check` passes with 0 errors.

**Proof the content matches**: both tools' lossless frames, compared at every frame (RGB24):

| Video | PSNR, GVE vs HyperFrames lossless frames | min | median | max |
|---|---|---|---|---|
| `bench/scene` (300 frames) | 21.9 dB average | 21.4 | 21.9 | 22.4 |
| `explainer` (570 frames) | 28.9 dB average | 26.6 | 28.9 | 52.9 |

No frame is an outlier, so timing matches throughout (a one-frame offset in a transition drops to
about 18 dB; that's how a wrong easing was caught and fixed during the port). The remaining
difference is text rasterization (GPUI's swash/cosmic-text vs Skia) and antialiasing. The scene
scores lower because it is mostly small text. Frames to look at, GVE left and HyperFrames right, from
each tool's lossless PNGs, in `bench/out/hf-compare/`:

| File | t | PSNR / SSIM |
|---|---|---|
| `scene-f150-gve-left-hf-right.jpg` | 5.00 s | 21.4 dB / 0.954 |
| `explainer-f60-gve-left-hf-right.jpg` (title card) | 2.00 s | 29.7 dB / 0.988 |
| `explainer-f101-gve-left-hf-right.jpg` (mid slide) | 3.37 s | 32.1 dB / 0.969 |
| `explainer-f331-gve-left-hf-right.jpg` (mid slide) | 11.03 s | 27.7 dB / 0.964 |
| `explainer-f390-gve-left-hf-right.jpg` (bar chart) | 13.00 s | 28.1 dB / 0.987 |
| `explainer-f441-gve-left-hf-right.jpg` (crossfade) | 14.70 s | 29.5 dB / 0.962 |
| `explainer-f555-gve-left-hf-right.jpg` (outro) | 18.50 s | 27.8 dB / 0.985 |
| `explainer-f390-mp4-default-gve-left-hf-right.jpg` | 13.00 s | the same frame from each tool's default MP4 |

I looked at each pair: same layout, colors, positions and animation state; text is very slightly
heavier in GPUI.

### Same encoder settings

What each tool lets you set:

- **GVE**: `--quality draft|standard|high|lossless` (x264 `ultrafast` CRF 23, `superfast` CRF 21,
  `fast` CRF 18, `libx264rgb` CRF 0) and `--format mp4|png-seq|raw|…`. No CRF or preset flag. One
  worker by design. x264 gets raw YUV 4:2:0 that GVE converts itself, `-threads 4`.
- **HyperFrames**: `--quality draft|standard|looks|delivery|high` (presets `ultrafast`/`faster`/`fast`;
  `looks`, the default, is `faster` CRF 16), `--crf N`, `--video-bitrate`, `--workers N|auto`,
  `--format mp4|png-sequence|…`, `--browser-gpu`. Captured with `ps` during renders, what it
  actually runs: Chrome screenshots as JPEG (quality 100; 80 for `draft`) piped into
  `ffmpeg -f image2pipe -vcodec mjpeg … -c:v libx264 -preset <p> -threads 5 -crf <n> -bf 0
  -x264-params aq-mode=3:aq-strength=0.8:deblock=1,1:… -pix_fmt yuv420p`.

The only setting both can express is **x264 `fast`, CRF 18, yuv420p**: GVE `--quality high`,
HyperFrames `--quality high --crf 18`. HyperFrames still adds `-bf 0` and its `x264-params`, which I
can't remove. To size that residue, I encoded the same GVE raw frames of the explainer both ways (3
runs each): HyperFrames' parameters were **1.2 s and 6 CPU-s cheaper** (16.9 vs 18.2 s) and
produced a 5.2 vs 4.8 MB file at 42.13 vs 42.04 dB. So the matched comparison slightly favors
HyperFrames.

### Same machine state

- `pgrep rustc` empty; nothing else running. HyperFrames' Chrome cache downloaded before the first
  run; no `hyperframes check` daemon alive during renders.
- One unmeasured warm-up round, then 5 rounds. Each round runs every config, alternating GVE and
  HyperFrames (GVE default, HF default, GVE matched, HF matched, GVE PNG, HF PNG, GVE raw, HF w3).
- `bench/measure.sh` (fixed in this commit): when every sampled pid had exited between `ps` and
  `awk`, it ran `awk` with no file arguments, which then read stdin and hung. Both `awk` calls and
  the measured command now read `/dev/null` as stdin, and the command runs under `/usr/bin/time`
  for rusage CPU. Memory: peak, over 100 ms samples, of PSS summed over every
  descendant (walked by parent pid, since HyperFrames starts Chrome in its own session). CPU: the
  larger of rusage (misses descendants that aren't reaped, which undercounts Chrome by 5 to 15 s) and
  the `/proc` sampler (misses each pid's last 100 ms). For GVE the two agree within 0.5 s.
- Medians of 5. Most configs spread under 5% across runs; a few single runs were up to 8% slow, and
  HyperFrames' PNG-sequence runs spread up to 20%.

### Configurations

- **Defaults**: `gve render scene.tsx -o out.mp4` vs `hyperframes render -o out.mp4` (auto picks 2
  workers here).
- **Best on this 5-core VM**: GVE has no knob (one pipeline; its fastest output is `--format raw`).
  HyperFrames' worker sweep, default quality:

  | `--workers` | 1 | 2 (auto) | 3 | 4 | 5 | 2, `--no-browser-gpu` |
  |---|---|---|---|---|---|---|
  | scene, wall | 18.99 | 14.89 | **12.70, 12.83, 12.97** | 13.04, 12.79, 13.04 | 13.19 | 17.78 |
  | scene, PSS | 802 | 978 | 1,151 to 1,222 | 1,307 to 1,347 | 1,481 | 973 |
  | explainer, wall | 43.28 | 28.95 | **26.07, 26.59, 26.55** | 26.70, 26.44, 26.72 | 27.50 | 36.65 |
  | explainer, PSS | 833 | 1,013 | 1,185 to 1,215 | 1,405 to 1,410 | 1,513 | 1,010 |

  3 and 4 workers tie on time; 3 uses 200 MB less, so **`--workers 3`** is HyperFrames' best here.
  `--no-browser-gpu` (SwiftShader) is slower. `draft` quality is faster but encodes at CRF 28 from
  JPEG quality 80, so it isn't a like-for-like setting.

## Results

All raw per-run lines: `out/hf-compare/*.txt` (local, git-ignored). Every output was checked with
`ffprobe -count_frames`: 1920x1080, yuv420p, 300 and 570 frames.

### (a) End to end, MP4 out

`bench/scene` (300 frames):

| Config | Wall (s) [5 runs] | fps | CPU (s) | Peak PSS | Peak RSS sum | Procs | File |
|---|---|---|---|---|---|---|---|
| GVE default | **4.52** [4.52, 4.48, 4.67, 4.52, 4.72] | 66.4 | 14.9 | 408 MB | 426 MB | 3 | 6.6 MB |
| HF default (2 workers) | 14.43 [14.43, 14.53, 14.26, 14.33, 14.43] | 20.8 | 42.8 | 1,027 MB | 1,879 MB | 14 | 12.3 MB |
| HF `--workers 3` | 12.92 [13.00, 12.77, 13.57, 12.86, 12.92] | 23.2 | 43.2 | 1,189 MB | 2,487 MB | 19 | 12.3 MB |
| GVE `fast` CRF 18 | **6.66** [6.55, 6.69, 6.66, 6.59, 6.67] | 45.0 | 25.9 | 635 MB | 653 MB | 3 | 5.7 MB |
| HF `fast` CRF 18, 3 workers | 14.60 [14.76, 15.07, 14.30, 14.60, 14.51] | 20.5 | 49.6 | 1,248 MB | 2,536 MB | 19 | 10.7 MB |

`explainer` (570 frames):

| Config | Wall (s) [5 runs] | fps | CPU (s) | Peak PSS | Peak RSS sum | Procs | File |
|---|---|---|---|---|---|---|---|
| GVE default | **12.80** [12.67, 12.94, 12.87, 12.80, 12.59] | 44.5 | 47.0 | 431 MB | 449 MB | 3 | 7.5 MB |
| HF default (2 workers) | 29.73 [29.73, 31.88, 30.05, 29.72, 29.60] | 19.2 | 101.5 | 1,019 MB | 1,881 MB | 14 | 8.7 MB |
| HF `--workers 3` | 26.38 [26.03, 27.01, 26.54, 26.38, 26.16] | 21.6 | 101.2 | 1,231 MB | 2,536 MB | 19 | 8.7 MB |
| GVE `fast` CRF 18 | **17.01** [16.89, 17.58, 17.03, 17.01, 16.86] | 33.5 | 69.7 | 611 MB | 629 MB | 3 | 5.1 MB |
| HF `fast` CRF 18, 3 workers | 28.71 [28.77, 28.43, 28.72, 28.71, 28.51] | 19.9 | 113.1 | 1,301 MB | 2,604 MB | 19 | 5.9 MB |

Ratios (HyperFrames / GVE, wall): defaults 3.19x and 2.32x; GVE default vs HyperFrames' best 2.86x
and 2.06x; matched x264 2.19x and 1.69x. CPU: 2.9x and 2.2x (defaults), 1.9x and 1.6x (matched).
PSS: 2.5x and 2.4x (defaults), 2.0x and 2.1x (matched).

Where the time goes. GVE, per frame (its own stderr summary, explainer default): JS 0.83 ms, layout
and paint 0.47 ms, GPU render and readback 18.8 ms (15.1 ms with no encoder competing for the 5
cores), YUV conversion 1.4 ms; x264 runs in parallel. HyperFrames reports its own stages (one
non-quiet run each): explainer default `rendered in 26.1s`: setup 1.1 s, capture 24.6 s with the
encode streaming alongside, assemble 0.1 s; with 3 workers 22.8 s. Its self-reported time leaves
out 2 to 4 s of process start, Chrome launch and teardown that the wall clock includes.

### (b) Render only, then the same encode

Each tool's lossless output, then one identical encode, `ffmpeg … -c:v libx264 -preset fast -crf 18
-pix_fmt yuv420p` (default x264 parameters, so no tool's extras). GVE's raw BGRA can stream
straight into that ffmpeg; HyperFrames' lossless option is a PNG directory, encoded afterwards.

| | scene | explainer |
|---|---|---|
| GVE `--format raw` alone (render, no encode) | 3.42 s · 8.9 CPU-s · 178 MB | 10.30 s · 35.7 CPU-s · 197 MB |
| GVE raw piped into the encode (one pipeline) | **7.33 s** · 29.8 CPU-s · 750 MB | **17.69 s** · 73.4 CPU-s · 734 MB |
| HF `--format png-sequence --workers 3` | 9.65 s · 23.0 CPU-s · 741 MB | 28.22 s · 82.5 CPU-s · 846 MB |
| + encode of HF's PNGs | 5.26 s · 21.4 CPU-s | 12.94 s · 57.9 CPU-s |
| **HF total** | **14.91 s** | **41.16 s** |
| GVE `--format png-seq` | 7.55 s · 32.0 CPU-s · 359 MB | 31.80 s · 145.4 CPU-s · 409 MB |
| + encode of GVE's PNGs | 6.13 s · 26.4 CPU-s | 10.87 s · 48.2 CPU-s |
| GVE total, via PNG | 13.68 s | 42.67 s |

Same-format PNG export is the one config where HyperFrames wins: on the explainer it is 1.13x faster
and uses 43% less CPU than GVE. GVE's PNG path sends RGBA to a single ffmpeg PNG encoder; that
encoder (zlib) costs more than GVE's whole render and also slows GVE's GPU stage (43.0 ms per frame
instead of 15.1, sharing 5 cores). HyperFrames' Chrome workers encode PNGs in parallel, and Chrome's
PNG encoder is cheaper. GVE's raw output plus an encoder is still 2.0x (scene) and 2.3x (explainer)
faster than the best HyperFrames pipeline.

### Quality: each encode against its own lossless frames

All frames, RGB24 (MP4 decoded honoring its BT.709 tags), each tool's MP4 against that same tool's
PNG sequence, so neither tool wins by encoding worse:

| Output | scene PSNR / SSIM / size | explainer PSNR / SSIM / size |
|---|---|---|
| GVE default (`superfast` CRF 21) | 34.44 dB / 0.9836 / 6.6 MB | 42.05 dB / 0.9849 / 7.5 MB |
| HF default (`faster` CRF 16, JPEG capture) | 35.93 dB / 0.9865 / 12.3 MB | 41.78 dB / 0.9869 / 8.7 MB |
| GVE `fast` CRF 18 | 35.03 dB / 0.9869 / 5.7 MB | 42.23 dB / 0.9862 / 5.1 MB |
| HF `fast` CRF 18 | 35.88 dB / 0.9867 / 10.7 MB | 41.64 dB / 0.9856 / 5.9 MB |

The outputs are comparable. At matched settings HyperFrames is 0.85 dB ahead on the scene (with a
1.9x larger file) and GVE is 0.6 dB ahead on the explainer; SSIM is within 0.001. HyperFrames'
default spends more bits (CRF 16): on the text-heavy scene that buys 1.5 dB at 1.9x the file size.
RGB24 PSNR is capped by 4:2:0 chroma on colored text for both tools, which is why the scene scores
about 35 dB.

## What agents feel

Single commands, fresh processes, 5 interleaved runs (median). Sub-second times are from
`/usr/bin/time` (10 ms resolution); memory is peak PSS from `bench/measure.sh`.

| Command | scene | explainer | Peak PSS (scene / explainer) |
|---|---|---|---|
| `gve frame scene.tsx --t 5 -o f.png` | **0.20 s** | **0.28 s** | 103 / 180 MB |
| `hyperframes snapshot --at 5 --no-end` | 2.26 s | 2.67 s | 405 / 449 MB |
| same, through `npx --yes hyperframes@0.10.46` | 2.73 s | 3.19 s | |
| `gve check scene.tsx` (runtime, classes, assets, overflow, off-frame, determinism; 21 and 45 sampled frames) | **0.04 s** | **0.12 s** | 18 / 31 MB |
| `hyperframes lint` (static) | 0.21 s | 0.32 s | 43 / 59 MB |
| `hyperframes check --json --no-cache` (lint, runtime, layout, contrast, craft in Chrome; 10 samples) | 4.18 s | 6.04 s | 640 / 738 MB |
| `hyperframes check --json` (unchanged project: returns the stored result) | 1.10 s | 1.09 s | 115 / 118 MB |

- After the page cache is dropped (`echo 3 > /proc/sys/vm/drop_caches`, 3 runs, explainer): `gve
  frame` 0.52 s (first ever 0.92 s) vs `hyperframes snapshot` 3.40 s (first ever 4.04 s). A full
  render barely changes: GVE 12.88 s, HyperFrames 30.39 s.
- `hyperframes snapshot` and `check` warm runs (straight after a previous call) are no faster than
  cold ones in 0.10.46. `check` caches its result, so an unchanged project answers in 1.1 s; after
  an edit it runs in full. The `gve check` and `hyperframes check` passes check different things
  (HyperFrames' does contrast and layout audits in a real browser); the times are what an agent
  waits for its tool's gate, not the same work.
- `npx` adds 0.5 to 0.6 s to every HyperFrames call when the package is already cached (`--version`:
  0.60 to 0.74 s through `npx`, 0.12 s direct).

### Install footprint

| | GVE | HyperFrames |
|---|---|---|
| The tool | `gve`, stripped: **37 MB** (15 MB gzipped; the release build with debuginfo is 276 MB) | `hyperframes` package and dependencies: 117 MB |
| Runtime | none (links libc, libm, libgcc, xcb, xkbcommon, alsa; loads Vulkan at run time) | Node 24: 140 MB (binary 121 MB, npm 19 MB) |
| Renderer | the system Vulkan driver (Mesa here, or a GPU driver) | chrome-headless-shell: 283 MB, plus 9 MB of other cache |
| Total | **37 MB** | **549 MB** |

Both need a system ffmpeg (here 0.4 MB binary plus 226 MB of shared libraries, not counted above).

## Where GVE wins, where it loses

Wins:
- **Render speed**: 2.1x to 3.2x faster end to end on both videos, against HyperFrames' default and
  its best worker count; 1.7x to 2.2x faster with identical x264 settings (whose residue favors
  HyperFrames). Raw render alone: 87.7 fps (scene) and 55.3 fps (explainer) on a software GPU.
- **CPU and memory**: 35 to 62% of the CPU-seconds and 40 to 51% of the memory for the same video,
  in 3 processes instead of 14 to 19.
- **Agent loop**: one frame in 0.2 to 0.3 s vs 2.3 to 2.7 s; the check gate in 0.04 to 0.12 s vs
  4 to 6 s; no browser, no Node, no `npx`.
- **Install**: 37 MB vs 549 MB.

Losses and ties:
- **PNG-sequence export is slower** than HyperFrames' on the explainer (31.8 vs 28.2 s) and costs
  1.8x the CPU. It's GVE's single ffmpeg PNG encoder, not rendering. Fixable (encode PNGs in
  parallel in-process, or a faster zlib level), not done here.
- **Quality per encode is a tie**: within 0.6 to 0.9 dB at matched settings, each way once.
- **HyperFrames does more in its check** (contrast, layout overlap and craft audits in a real
  browser). `gve check` is fast partly because it does less.
- **HyperFrames scales with workers; GVE doesn't try.** HyperFrames gets 1.5x to 1.7x from 1 to 3
  workers at +350 to 420 MB. GVE's single pipeline already keeps the 5 cores busy (llvmpipe threads plus
  x264), and M0/perf-results showed extra workers buy under 8%.

## Caveats

- **Software GPU on both sides.** GVE draws with llvmpipe (Vulkan on the CPU); HyperFrames' Chrome
  uses software GL. On this VM, GPU raster is the largest cost for both, and both compete with x264
  for the same 5 cores. A real GPU (for example Metal on macOS) would speed up both, likely GVE's
  GPU stage most (it's 15 to 20 ms of each frame here), while HyperFrames would still pay for
  Chrome's screenshot and JPEG round trip per frame. Not measured; this VM has no GPU.
- **One machine, two videos.** The explainer is a realistic template; neither has video clips,
  images, blur or 3D. M0 and `perf-results.md` cover other GVE scenes.
- **Not quite the same x264 parameters** in the matched rows (HyperFrames adds `-bf 0` and
  `aq-mode=3:aq-strength=0.8:deblock=1,1`); measured above to favor HyperFrames by about 1.2 s on
  the explainer.
- **HyperFrames is run directly**, not through `npx`, in every render and check number except the
  `npx` row.
- **Single-file port.** HyperFrames recommends one sub-composition per scene; whether that changes
  its speed wasn't measured.
- **The agent-loop rows were measured before one cosmetic fix**: the explainer port first used the
  wrong GSAP easing (`power3`, quartic) and a `color: transparent` spacer that `check` flagged. Both
  were fixed and all render rows re-run; `snapshot`, `lint` and `check` do the same work regardless
  of the easing curve, so those rows weren't re-run (`check` was re-verified: 0 errors).

## Commands

```sh
# Build, tools, versions
scripts/cargo-gate build --release
npm install --prefix ~/hf-bench hyperframes@0.10.46
export HYPERFRAMES_NO_TELEMETRY=1 HF=~/hf-bench/node_modules/.bin/hyperframes
$HF browser ensure            # chrome-headless-shell 158.0.8127.107 into ~/.cache/hyperframes
pgrep rustc || echo idle

# HyperFrames worker sweep (one run each; 3 and 4 repeated twice more)
for w in 1 2 3 4 5; do (cd bench/hyperframes-explainer && ../measure.sh sweep-w$w $HF render --quiet --workers $w -o /tmp/s.mp4); done
(cd bench/hyperframes-explainer && ../measure.sh sweep-nogpu $HF render --quiet --no-browser-gpu -o /tmp/s.mp4)

# (a) and the render-only PNG/raw rows: warm-up + 5 interleaved rounds, both videos
HF=$HF bench/hf-compare.sh 5 | tee out/hf-compare/results.txt   # ONLY=scene|explainer for one

# (b) the same encode on each tool's lossless output (5 interleaved runs)
ENC="-c:v libx264 -preset fast -crf 18 -pix_fmt yuv420p"; O=out/hf-compare
bench/measure.sh gve-raw+enc sh -c "target/release/gve render templates/explainer/scene.tsx --format raw -o - | ffmpeg -v error -y -f rawvideo -pix_fmt bgra -s 1920x1080 -r 30 -i - $ENC $O/gve-rawenc.mp4"
bench/measure.sh hf-png-enc ffmpeg -v error -y -framerate 30 -i $O/explainer-hf-png/frame_%06d.png $ENC $O/hf-pngenc.mp4
bench/measure.sh gve-png-enc ffmpeg -v error -y -framerate 30 -i $O/explainer-gve-png/f-%05d.png $ENC $O/gve-pngenc.mp4

# x264 parameter residue: same raw frames, GVE's vs HyperFrames' parameters
A="-c:v libx264 -preset fast -crf 18 -bf 0 -x264-params aq-mode=3:aq-strength=0.8:deblock=1,1 -pix_fmt yuv420p"
bench/measure.sh x264-hf sh -c "target/release/gve render templates/explainer/scene.tsx --format raw -o - | ffmpeg -v error -y -f rawvideo -pix_fmt bgra -s 1920x1080 -r 30 -i - $A /tmp/x.mp4"

# Quality: each MP4 vs its own tool's PNGs, all frames (GVE PNGs are f-%05d from 0, HF's frame_%06d from 1)
L='[0:v]format=rgb24,setpts=N/30/TB[a];[1:v]format=rgb24,setpts=N/30/TB[b];[a][b]'
ffmpeg -i $O/explainer-gve-default.mp4 -framerate 30 -i $O/explainer-gve-png/f-%05d.png -lavfi "${L}psnr" -f null -
ffmpeg -i $O/explainer-hf-default.mp4 -framerate 30 -i $O/explainer-hf-png/frame_%06d.png -lavfi "${L}ssim" -f null -
# Content match: GVE PNGs vs HF PNGs, per frame
ffmpeg -framerate 30 -i $O/explainer-gve-png/f-%05d.png -framerate 30 -i $O/explainer-hf-png/frame_%06d.png -lavfi "${L}psnr=stats_file=/tmp/ps.txt" -f null -

# Agent loop (5 interleaved runs each)
/usr/bin/time -f %e target/release/gve frame templates/explainer/scene.tsx --t 5 -o /tmp/f.png
/usr/bin/time -f %e target/release/gve check templates/explainer/scene.tsx
(cd bench/hyperframes-explainer && /usr/bin/time -f %e $HF snapshot --at 5 --no-end -o /tmp/snap)
(cd bench/hyperframes-explainer && /usr/bin/time -f %e $HF lint)
(cd bench/hyperframes-explainer && ../measure.sh hf-check $HF check --json --no-cache)
sync; echo 3 | sudo tee /proc/sys/vm/drop_caches   # before each cold-cache run

# Install footprint
strip -o /tmp/gve-stripped target/release/gve && ls -l /tmp/gve-stripped
du -sh ~/hf-bench/node_modules ~/.cache/hyperframes "$(dirname "$(which node)")/node" "$(dirname "$(which node)")/../lib/node_modules/npm"
```
