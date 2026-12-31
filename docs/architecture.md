# GVE architecture contract

Builders code against this file. Change it only through the lead.

## The one rule
A video is a pure function of time. `scene.tsx` → (oxc) → JS → (QuickJS) resolve pass → **plain-data node tree** → (Rust bridge) GPUI elements → headless frame → ffmpeg. Nothing animates by itself; nothing keeps state between frames.

## Scene module (what agents write)
```tsx
import { useTime, Sequence, interpolate } from "gve"
export const meta = { width: 1920, height: 1080, fps: 30, duration: 10 }   // seconds
export default function Video() { const t = useTime(); return <div class="size-full bg-black" /> }
```
- The default export is a component. It's called with props `{ t, frame, fps, width, height }`.
- The JSX runtime is **lazy**, like React: `jsx()` returns element descriptions. The runtime then resolves the tree top-down, so components can read time from context (`useTime()` seconds, `useFrame()` frames, `useVideo()` meta), and `<Sequence from duration>` shifts time for its subtree. There is no `useState` or `useEffect` (calling them throws a clear error).
- Determinism: `Math.random` is seeded per frame from (frame index), `Date.now()` / `new Date()` are frozen at 0, and there's no network or filesystem access from scripts.

## Node tree (JS → Rust), JSON
```ts
type Node = string | Element                          // strings are text
type Element = { type: Tag; props: Props; children: Node[] }
```
Common props on every element: `class?: string` (Tailwind), `style?: Record<string, string|number>`, `id?: string`.

| type | extra props | notes |
|---|---|---|
| `div` | none | Every block tag (`p`, `h1`–`h6`, `section`, `main`, `header`, `footer`, `ul`, `li`, `button`, …) is emitted as `div`. |
| `span` | none | Inline text run inside a text block (rich text: per-run color, weight, size, decoration, background). |
| `img` | `src` | Project-relative path to PNG/JPG/WebP/GIF/SVG. |
| `svg` | `markup` | An inline `<svg>` subtree is serialized to SVG markup by the JS runtime and rasterized by resvg. Cached by markup hash. Only the 128 px squares it draws in are uploaded, unless it's rotated, scaled, clipped by its box or has rounded corners. On hardware GPUs, SVGs in a simple subset draw as GPU paths instead (`svg_gpu.rs`), so edges can differ slightly between machines; software renderers (llvmpipe) keep resvg. `GVE_SVG_GPU=1`/`0` forces either route. |
| `video` | `src`, `time` (seconds into the media file, already computed in JS from trim and speed), `rate`, `volume`, `muted`, `key` | Rust decodes the frame at `time`. Unless muted, its audio is mixed like an `audio` node with the same `key`/`rate` rules. |
| `audio` | `src`, `time`, `rate`, `volume`, `key` | Emitted every frame it's audible; the mixer stitches per-frame slices. Not drawn. |
| `sequence` | `name`, `from`, `duration` (absolute seconds), `exiting` (true while a `TransitionSeries` changes from it to the next one; only `check` reads it) | Top-level sequences are always emitted, even when inactive (then with no children), so the timeline is visible at any t. Nested sequences are emitted only while their parent is active, with their window clipped to the parent's. Lays out as `absolute inset-0` unless `class` says otherwise. |

Rust owns the type in `crates/gve/src/tree.rs`. Unknown types or props are errors.

## Style API (Rust)
`crate::style::parse(class: &str, style: &serde_json::Map<String, Value>) -> Parsed`
```rust
pub struct Parsed {
    pub refinement: gpui::StyleRefinement,      // layout, box, text (refinement.text), opacity …
    pub transform: Transform,                   // translate/rotate/scale/origin; identity if none
    pub object_fit: Option<ObjectFit>,          // img/video
    pub diagnostics: Vec<Diagnostic>,           // unknown class, unsupported value, … (never panics)
}
```
- The `style` object overrides classes. Keys use camelCase CSS-like names (`opacity`, `x`, `y`, `scale`, `rotate`, `width`, `backgroundColor`, `color`, `fontSize`, …). Numbers are px, or degrees for rotate.
- 1rem = 16px. Tailwind v4 palette and spacing scale. Arbitrary values (`w-[123px]`, `bg-[#0b0b0d]`) and opacity modifiers (`bg-black/50`) are supported.

## Module ownership (crates/gve/src)
| Module | Owns |
|---|---|
| `tree.rs` | Node types (lead) |
| `js/` | oxc transpile, module loader, QuickJS host, determinism, source-mapped errors. Public: `Scene::load(path)`, `scene.meta`, `scene.frame(t) -> Result<Node>` |
| `style/` | Tailwind + style-object parser |
| `bridge.rs`, `assets.rs` | Node → GPUI elements; images, SVG, fonts |
| `render.rs` | Headless app, frame loop, ffmpeg |
| `main.rs` | CLI |
| `../../js/` (repo `js/`) | The `gve` JS library (TypeScript, transpiled at load by the embedded oxc; no JS build step). Tests run with `node --test` (Node strips types). |

## One renderer everywhere (Linux and macOS)
- Frames are always rendered by GPUI's **wgpu headless renderer**: Vulkan (llvmpipe here) on Linux, Metal through wgpu on macOS. Our GPUI patches (transforms, letter-spacing) only need wgpu shaders.
- Studio does **not** draw the video with the window's native renderer. It shows the exact frame the export path produces (rendered offscreen with wgpu, displayed as an image). Preview pixels = export pixels, and GPUI's Metal renderer never needs patching.
- Studio draws ahead: between requests its render thread draws the rest of the video at the window's size and keeps it LZ4-packed in memory (`studio/ready.rs`, 256 MB at most), and the window shows those frames without waiting for it. A picture is found by a digest of its node tree, so after a save the unchanged frames are ready again and a changed one can't show its old picture. An image, a font or another video size starts over. Paused frames (full size) and smaller previews each have their own renderer: one that changes size decodes and uploads everything again.
- `meta.fps` is a number and may be fractional (29.97, 23.976). Frame `i` is at `t = i / fps`.

## Build rules
- Builders build and test on boat.dev through `scripts/boat-box` (default boxes from the `gve-dev` snapshot, at most 2 per agent, 30 min idle stop, deleted when done). On the VM, every cargo command goes through `scripts/cargo-gate` and uses `--release` (one profile, one GPUI compile; the disk is small). One shared target dir (repo `/target`). The machine has 8 GB RAM and a software GPU (llvmpipe).
- Fonts: bundled or project `fonts/` only, never system fonts.
- To see Studio without a display: `scripts/studio-shot <scene> <seconds> <WxH> <out.png>` (Linux, Xvfb).
- GPUI is vendored in `vendor/gpui`. Patches land as separate commits there.
- Performance budget: every merge runs `scripts/bench-check <base gve> <candidate gve>`, the target branch's build against the PR's, both built on the same box. It compares render, check and Studio without a window (reload, paused frame, playback). More than 10% slower on any of them blocks the merge (a failure is run once more: boats are noisy, a real slowdown fails both times), unless the change adds a feature that inherently costs time and the PR says why.
