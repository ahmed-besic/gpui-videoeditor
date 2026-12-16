<img src="assets/icon.svg" width="96" height="96" alt="GVE icon: stacked video frames with a play button">

# GVE

**Videos as code, rendered natively on the GPU.** A video is one TSX file: a component that is a pure function of time, styled with Tailwind classes. `gve` renders it frame by frame with [GPUI](https://github.com/zed-industries/gpui) (Zed's UI framework) and ffmpeg. No browser, no Node, no build step.

![Demo: the product-launch template, rendered by GVE](docs/media/demo.gif)

- **Fast:** 1 min 42 s of 1080p video in **8.3 s** on an M1 Pro (~370 fps). **2–3× faster** than HyperFrames (HTML in headless Chrome) on the same machine and content, with **~2.4× less memory**.
- **Small:** one binary of **25–37 MB** (a 10–15 MB download) vs 549 MB for Node + Chrome + HyperFrames. Needs only ffmpeg.
- **Quick feedback:** a single frame in **0.3 s** (~10× faster), `gve check` in **0.1 s** (~50× faster).
- **Built for AI agents:** plain files, a fast `check → sheet → render` loop, and a guide written for agents ([docs/AGENTS.md](docs/AGENTS.md), with [docs/REFERENCE.md](docs/REFERENCE.md)).

<sub>How these were measured: same Linux VM for both tools (5 cores, no GPU), same scenes, matched x264 settings where noted, medians of 5 interleaved runs. Full method and caveats in [Performance](#performance) and [docs/hyperframes-comparison.md](docs/hyperframes-comparison.md).</sub>

```tsx
import { interpolate, useTime } from "gve"

export const meta = { width: 1920, height: 1080, fps: 30, duration: 4 }

export default function Video() {
  const t = useTime() // seconds
  const opacity = interpolate(t, [0, 1], [0, 1], { extrapolateRight: "clamp" })
  return (
    <div class="size-full flex items-center justify-center bg-slate-950 text-white">
      <h1 class="text-8xl font-bold" style={{ opacity, y: (1 - opacity) * 40 }}>Hello</h1>
    </div>
  )
}
```

```sh
gve render scene.tsx -o hello.mp4
```

## Features

- **TSX + Tailwind v4** on an embedded QuickJS runtime (transpiled with oxc, source-mapped errors). A React-like API in seconds: `useTime`, `<Sequence>`, `interpolate`, `spring`, easing, transitions, captions.
- **npm packages** (ESM and CommonJS), JSON/CSV/SRT/VTT imports, a component kit (titles, charts, counters, code blocks, backgrounds) and 5 templates.
- **Deterministic**: seeded `Math.random`, frozen `Date`, no network or file access from scripts. The same frame always gives the same bytes.
- **Rendering**: 2D and perspective transforms, gradients, shadows, text shadows, element blur, backdrop blur, inline SVG, images, motion blur.
- **Media**: frame-accurate video decoding, a sample-accurate audio mixer, A/V mux.
- **Outputs**: MP4 (H.264, BT.709), ProRes 4444, WebM VP9 with alpha, PNG sequence, GIF.
- **Agent tools**: `gve check` (overflow, overlap, contrast, off-canvas, nondeterminism…), `gve inspect` (layout tree at a time), `gve sheet` (contact sheet), `gve types` (TypeScript declarations).
- **Studio**: `gve studio scene.tsx` opens a live-reloading preview with playback, a timeline and audio. It shows exactly the frames `render` exports.

### Studio

![Studio playing the product-launch template; the chart's title and last bar change live when scene.tsx is saved](docs/media/studio.webp)

| Preview with timeline | Errors show over the last good frame |
|---|---|
| ![Studio playing the explainer template, with the timeline of its sections](docs/media/studio-07-playing-3s.png) | ![Studio showing a syntax error with the source line, over the last good frame](docs/media/studio-04-syntax-error-overlay.png) |

Save the scene file and the preview updates on the next frame. Space plays, arrow keys step frames, the timeline shows each `<Sequence>`.

![Contact sheet of the explainer template, made with gve sheet](docs/media/explainer-sheet.jpg)

## Performance

### Render speed

1080p at 30 fps, default MP4 settings (x264 superfast, CRF 21), wall time including encoding. The short video is `bench/scene.tsx`; the long one is `bench/long.sh` (three templates back to back, twice).

| Machine | 10 s video (300 frames) | 1 min 42 s video (3,060 frames) | Speed |
|---|---|---|---|
| MacBook Pro, M1 Pro (Metal) | **0.9 s** | **8.3 s** | ~370 fps, 12× real time |
| Linux VM, 5 cores, no GPU (software Vulkan) | 4.0 s | ~55 s | ~57 fps, 2× real time |

On the M1 Pro, drawing, reading back and converting a frame together take about 1.5 ms; the x264 encoder is the limit.

### Against HyperFrames

[HyperFrames](https://github.com/heygen-com/hyperframes) renders HTML/CSS/GSAP in headless Chrome. Both tools rendered the same content on the same Linux VM (no GPU for either): `bench/scene` and GVE's explainer template ported to HyperFrames without simplifications. Medians of 5 interleaved runs.

| | GVE | HyperFrames | GVE advantage |
|---|---|---|---|
| Scene, 300 frames, defaults | **4.5 s** | 14.4 s | 3.2× |
| Explainer, 570 frames, defaults | **12.8 s** | 29.7 s | 2.3× |
| Explainer, same x264 settings (HyperFrames with 3 workers) | **17.0 s** | 28.7 s | 1.7× |
| Peak memory (explainer, defaults) | **431 MB** | 1,019 MB | 2.4× less |
| CPU time (explainer, defaults) | **47 s** | 102 s | 2.2× less |
| One frame (`gve frame` vs `hyperframes snapshot`) | **0.28 s** | 2.67 s | ~10× |
| Check a scene (`gve check` vs `hyperframes check`) | **0.12 s** | 6.04 s | ~50× |
| Install size | **37 MB** | 549 MB | 15× smaller |

Quality is a tie: at the same x264 settings, measured against each tool's own lossless render, the two are within 0.9 dB PSNR of each other. HyperFrames is faster at exporting PNG sequences (28.2 s vs 31.8 s on the explainer). Method, raw numbers and caveats: [docs/hyperframes-comparison.md](docs/hyperframes-comparison.md).

### Real-world port on a Windows laptop

Not a best case but a typical one: a real video, an everyday laptop with other work running, and an agent doing the port. A coding agent ported an existing 95-second marketing explainer, built as HTML and rendered with headless Chrome, to GVE in about 16 minutes. It matched the original's text, numbers, colours, layout and animation timing; side-by-side frames can't be told apart by eye. Both versions then rendered the full video on the same machine: an HP OMEN 15 laptop (Intel Core i7-8750H, 6 cores; NVIDIA GeForce RTX 2060; 32 GB RAM; Windows 11), both at x264 CRF 18.

| | Original (HTML + Chrome) | GVE | Difference |
|---|---|---|---|
| Full 95 s video | 213 s | **43 s** | ~4.9× faster |
| Rendering speed | 13 fps | **66 fps** | |
| CPU time, all processes | 598 s | **182 s** | 3.3× less |
| Peak memory, whole process tree | 2.6 GB | **0.8 GB** | 3.3× less |
| Processes started | 89 | **3** | |
| Video file size | 3.26 MB | 2.13 MB | |

Caveats: one run of each, on a busy machine (other Chrome and Node processes, 25–100% CPU before each run). On an idle machine the speed gap is likely closer to 1.5–2×; the memory and process numbers don't depend on load. GVE was an early v0.1.0 build using `--quality high` (x264 preset `fast`). Most of what the port had to work around then (variable-font weights, font features, multi-stop gradients, balanced wrapping, per-corner radii, a choice of x264 preset) has since been added.

## Install

### Download

Get a binary from the [latest release](https://github.com/ahmed-besic/gpui-videoeditor/releases/latest). Every platform also needs **ffmpeg 7 or newer** (with `ffprobe`) on `PATH`.

| Platform | File | ffmpeg |
|---|---|---|
| macOS 11+ on Apple Silicon | `gve-v0.1.0-aarch64-macos.tar.gz` | `brew install ffmpeg` |
| Linux x86_64, glibc 2.35+ (Ubuntu 22.04+), with a Vulkan driver (software lavapipe works) | `gve-v0.1.0-x86_64-linux.tar.gz` | your package manager, or a static build from [BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds/releases) |
| Windows 10/11 x86_64 (DirectX 12; works without a GPU too) | `gve-v0.1.0-x86_64-windows.zip` | `winget install Gyan.FFmpeg` |

```sh
# macOS example
curl -L https://github.com/ahmed-besic/gpui-videoeditor/releases/download/v0.1.0/gve-v0.1.0-aarch64-macos.tar.gz | tar xz
cd gve-v0.1.0-aarch64-macos
./gve new my-video --template explainer
./gve render my-video/scene.tsx -o my-video.mp4
```

The binaries aren't code-signed. On macOS, if you downloaded with a browser, run `xattr -d com.apple.quarantine gve` once. On Windows, SmartScreen may warn about an unknown publisher (More info → Run anyway).

### Build from source

Requirements: Rust (rustup installs the version pinned in `rust-toolchain.toml`), ffmpeg 7+, and macOS, Windows, or Linux with a Vulkan driver.

```sh
git clone https://github.com/ahmed-besic/gpui-videoeditor
cd gpui-videoeditor
cargo build --release          # the first build compiles GPUI and takes a few minutes
./target/release/gve new my-video --template explainer
./target/release/gve studio my-video/scene.tsx
```

Templates: `blank`, `explainer`, `vertical-short`, `product-launch`, `data-story`.

## Commands

```
gve new <dir> [--template NAME]       start a project (includes AGENTS.md, REFERENCE.md, gve.d.ts)
gve check <scene.tsx>                 find layout, contrast and determinism problems
gve frame <scene.tsx> --t 2.5         render one frame to PNG
gve sheet <scene.tsx> --every 1s      contact sheet of the whole video
gve inspect <scene.tsx> --t 2.5       laid-out node tree at a time
gve render <scene.tsx> -o out.mp4     render (--range, --quality, --format, --motion-blur)
gve studio <scene.tsx>                live preview
gve probe <media>                     media info
gve types                             TypeScript declarations for the gve library
```

Every command takes `--json` for machine-readable output.

## How it works

`scene.tsx` → oxc → QuickJS resolves the component tree for time `t` → a plain-data node tree → GPUI elements → wgpu renders offscreen → frames are piped to ffmpeg. Nothing animates by itself and nothing is kept between frames, so any frame can be rendered on its own. See [docs/architecture.md](docs/architecture.md).

## Repository layout

| Path | What |
|---|---|
| `crates/gve` | The `gve` binary: CLI, JS runtime, Tailwind parser, bridge to GPUI, renderer, media, Studio |
| `js/` | The `gve` and `gve/kit` TypeScript library, embedded in the binary |
| `templates/` | Project templates for `gve new` |
| `vendor/gpui` | A patched copy of GPUI (see [vendor/gpui/PATCHES.md](vendor/gpui/PATCHES.md)) |
| `bench/` | Benchmarks, including the HyperFrames comparison |
| `docs/` | Architecture, the agent guide, benchmark results, open follow-ups |

## Development

```sh
cargo test --release            # Rust tests, including golden frames
node --test js/*.test.ts js/kit/*.test.ts   # JS library tests
scripts/bench-check             # performance budget against bench/baseline.txt
```

Known gaps and planned work are in [docs/review-followups.md](docs/review-followups.md).

## License

GVE is licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.

Third-party code and assets keep their own licenses:

- `vendor/gpui`: GPUI by Zed Industries, Apache-2.0 ([vendor/gpui/LICENSE-APACHE](vendor/gpui/LICENSE-APACHE)), with the changes listed in [vendor/gpui/PATCHES.md](vendor/gpui/PATCHES.md).
- Fonts: IBM Plex Sans and Serif, and Lilex, under the SIL Open Font License 1.1 (license files next to the fonts in `assets/fonts` and `vendor/gpui/assets/fonts`).
