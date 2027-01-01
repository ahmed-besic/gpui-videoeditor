# Writing videos with GVE

Read this before writing a GVE video. A video is one TSX file: a component that is a **pure function of time**, styled with Tailwind classes. `gve` renders it frame by frame to MP4 on the GPU (no browser). Every API's signature, defaults and an example are in `gve.d.ts`; everything else is in `REFERENCE.md` (index at the end).

## The contract

- `scene.tsx` exports `meta` and a default component. The component runs **once per frame**, in any order, maybe in parallel processes.
- **Seconds everywhere**: `meta.duration`, `useTime()`, `<Sequence from duration>`, `delay`, `trimStart`. Frames only exist in `useFrame()`, `meta.fps` and `gve render --range A..B` (frame numbers, or seconds with a unit: `2s..4s`).
- **No state.** Derive everything from time. `useState`, `useEffect` and `useRef` throw. Don't mutate module-level variables while rendering (module-level constants are fine).
- **Deterministic.** `Math.random()` is seeded per frame (use `random(seed)` for values that must stay put across frames), `Date.now()` is 0, and scripts have no network or filesystem access.

## Project layout

```
my-video/
  scene.tsx        the video (any name; pass it to gve)
  AGENTS.md  REFERENCE.md  gve.d.ts  tsconfig.json   written by gve new (tsc -p my-video type-checks)
  fonts/           optional .ttf/.otf/.ttc/.otc/.woff/.woff2, used by family name: font-[Inter]
  logo.svg, clip.mp4, music.mp3, words.json, data.csv …   assets, next to the scene
```

`src` paths are relative to the project folder; imports are relative to the importing file; nothing outside the folder can be read. Imports: `"gve"`, `"gve/kit"`, `"gve/math"`, `.tsx/.ts/.jsx/.js/.mjs/.cjs`, `.json` (parsed), `.csv/.srt/.vtt/.txt/.md` (a string), and DOM-free npm packages.

## The work loop

1. `gve new my-video --template explainer` (or `blank`, `vertical-short`, `product-launch`, `data-story`, `math`). For a 9:16 video start from `vertical-short`. `gve new .` uses the current folder, which must be empty.
2. `gve check scene.tsx`: fix everything it reports. It exits 1 on errors. The one warning you may silence is `overlap`, when you mean it: class `overlap-ok` (see Pitfalls). Give rows of an animated list a stable `id`: `check` then reports a row's problem once, not again at every place it moves to.
3. `gve sheet scene.tsx -o /tmp/sheet.png`, then open the PNG: the whole video in one image. Zoom in with `gve frame scene.tsx --t 2.5 -o /tmp/f.png`. `check` only looks every 0.5 s and at each sequence's first and last frame, so look at fast motion yourself: `gve sheet scene.tsx --at 1,1.05,1.1,1.2`.
4. Measure instead of guessing: `gve inspect scene.tsx --t 2.5` lists every box's position, size and flags. If the video has sound, `gve probe scene.tsx` measures its mix: for web video aim for about -14 LUFS and a true peak below -1 dBTP, with no silence you didn't plan.
5. Repeat 2–4 until `check` is clean and the sheet looks right, then show it: `gve render scene.tsx --quality draft -o draft.mp4`. A draft is the whole video, sound included, in about a quarter of the time: same layout and timing, but 540p, 20–30 fps and without motion blur. Send one after every change someone wants to see, and say it's a draft. If they have `gve studio` open, saving is enough: it shows the change at once.
6. When they're happy with it, `gve render scene.tsx -o out.mp4`. Never hand over a draft as the finished video.

| Command | For |
|---|---|
| `gve new [dir] [--template NAME]` | A project folder from a template (the folder must be new or empty; no `dir` means the current folder). |
| `gve check <scene>` | Layout, contrast, asset, style and determinism problems, each with its line in your code, the element's path and how to fix it. |
| `gve sheet <scene> [--every 1s \| --at 0,1.5,3]` | A contact sheet of the whole video, each tile labelled with its time and sequences. |
| `gve frame <scene> --t T [--scale 0.5]` | One frame as a PNG. |
| `gve inspect <scene> --t T` | The laid-out boxes at a time: `x,y w×h` in video px, and what's wrong. |
| `gve render <scene> [-o out.mp4] [--quality draft]` | The video (also ProRes/WebM with alpha, PNG sequence, GIF). `--quality draft` while it's still changing, without it for the finished one. |
| `gve studio <scene>` | A live-reloading preview window with a timeline, for a person: it runs until closed and shows errors in its window. Look for yourself with `check`, `sheet` and `frame`. |
| `gve probe <media \| scene>` | A media file's duration, size, fps and audio, for timing cuts, and how it sounds: loudness, true peak, silences. For a scene, its final mix, without drawing the video. |
| `gve types [-o gve.d.ts]` | Writes the declarations again (after updating `gve`). |
| `gve update` | Installs the newest release. `gve new` does this by itself; other commands only say when there is one. A new version can change how a video looks, so finish the video you're on first. |

Every command takes `--json` and `--help`. Times are seconds (`2.5` or `2.5s`).

## Notes from Studio

The user writes notes in Studio (pause, click the video, type); Studio saves them in `scene.notes.json` next to the scene. When asked to do the notes:
1. `gve check scene.tsx` lists each open note: `note[id] t=… element "text": the note`. A section note gives a range, `t=3.00–5.00s` (`until` in the file): it's about that whole stretch, like "this drags".
2. Handle each one (`t` and the element path say where; `gve inspect --t` helps).
3. In `scene.notes.json`, set that note's `"status": "done"` and a one-line `"reply"` saying what changed (`"title now starts at 0.4s"`). Never delete notes or change other fields.

## One example

```tsx
import { Easing, fade, interpolate, linearTiming, spring, TransitionSeries, useTime } from "gve"
import { Background, Counter, TitleCard } from "gve/kit"

export const meta = { width: 1920, height: 1080, fps: 30, duration: 7 }

const clamp = { extrapolateLeft: "clamp", extrapolateRight: "clamp" } as const

function Stat() {
  const t = useTime() // seconds; restarts at 0 in every sequence
  const pop = spring({ t, delay: 0.2, config: { damping: 12 } })
  const p = interpolate(t, [0.6, 1.2], [0, 1], { ...clamp, easing: Easing.out(Easing.cubic) })
  return (
    <div class="size-full flex flex-col items-center justify-center gap-6">
      <div style={{ scale: pop }}>
        <Counter value={2_400_000} prefix="$" compact class="text-9xl font-bold text-emerald-400" />
      </div>
      <p class="text-5xl text-white/80" style={{ opacity: p, y: (1 - p) * 30 }}>revenue this quarter</p>
    </div>
  )
}

export default function Video() {
  return (
    <div class="size-full text-white">
      <Background preset="grid" />
      <TransitionSeries>
        <TransitionSeries.Sequence duration={3.5} name="Title">
          <TitleCard eyebrow="Q4 report" title="A record quarter" />
        </TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={fade({ shouldFadeOutExitingScene: true })} timing={linearTiming({ duration: 0.5 })} />
        <TransitionSeries.Sequence duration={4} name="Stat"><Stat /></TransitionSeries.Sequence>
      </TransitionSeries>
    </div>
  )
}
```

## What you'll use most

From `"gve"` (signatures and examples in `gve.d.ts`):
- **Time**: `useTime()` (seconds since the enclosing sequence started). `<Sequence from={2} duration={3}>` shows its children from 2 s to 5 s as a full-frame layer (`absolute inset-0`). `<Series>` + `<Series.Sequence duration offset>` play back to back; `<Loop duration times>` repeats.
- **Transitions**: `<TransitionSeries>` with `<TransitionSeries.Transition presentation timing />` between sequences (each one overlaps its neighbours and shortens the total by its length, so `meta.duration` = sequences − transitions; `check` doesn't notice a cut-off or empty ending). `<Transition in out>` animates one element in and out with its sequence. Presentations: `fade`, `slide` (pushes), `wipe`, `zoom`, `flip`, `cube`; timings: `linearTiming`, `springTiming`. Over a shared background use `fade({ shouldFadeOutExitingScene: true })` or `slide` in push mode.
- **Animation**: `interpolate(t, [0, 1], [0, 100], { easing, extrapolateRight: "clamp" })` (it extends by default: **clamp** when a value must stop), `interpolateColors`, `spring({ t, delay, config })`, `Easing.out(Easing.cubic)` and friends, `stagger(i, each, start)`, `random(seed)`, `noise2D/3D`.
- **Text**: `splitWords`/`splitChars` (one span per piece, in a `flex flex-wrap` parent), `typewriter`, `<Captions words look>` (karaoke, pop, line, box, typewriter), `parseSRT`/`parseVTT`/`cuesToWords`, `parseCSV`.
- **Kinetic type**: place each word by its centre, and it turns and grows in place: `<div class="absolute whitespace-nowrap text-[220px] font-black leading-none" style={{ left: 960, top: 540, x: "-50%", y: "-50%", scale, rotate }}>`. To size and space words, read their widths from `gve inspect` at a time when they're unscaled and unrotated.
- **Drawing a chart in** from left to right: widen an `overflow-hidden` wrapper around an SVG of fixed size, `<div class="overflow-hidden" style={{ width: 900 * p }}><svg viewBox="0 0 900 480" class="w-[900px] h-[480px]">…</svg></div>`. `width={900} height={480}` on the `<svg>` does the same. Without its own size the SVG shrinks to the wrapper.

From `"gve/kit"` (dark, sized for 1080p; `class` overrides; `delay` in seconds): `TitleCard`, `LowerThird`, `KineticText`, `LogoReveal`, `Callout`, `BarChart`, `LineChart` (one line from `data`, or several with a legend from `series={[{ name, color, data }]}`: never overlay two charts; both charts take `light` on a light background), `Counter` (count or odometer roll, never jiggles), `ProgressBar`, `CodeBlock`, `Background` (put it first), plus `formatNumber`/`formatAs`.

From `"gve/math"`, for equations: `tex(String.raw`\frac{a}{b}`, { x, y, size })` typesets LaTeX (built in, nothing to install), and inside an `<svg>` `<Write glyphs={…}>` writes it by hand and `<Morph from={…} to={…}>` turns one equation into the next: symbols they share travel. Color symbols by name, `colors={{ x: "#58c4dd" }}`. See the `math` template and REFERENCE.md.

**Styling**: Tailwind v4 classes for layout (`flex`, `grid`, `absolute inset-0`, `w-[740px]`, `gap-8`, `p-24`), color (`bg-slate-950`, `text-white/70`), gradients (`bg-linear-to-r from-sky-400 via-indigo-500 to-fuchsia-500`, `bg-radial from-sky-400/60 to-transparent to-70%` for a soft glow), text (`text-8xl font-bold leading-tight tracking-tight text-balance tabular-nums`), effects (`rounded-3xl shadow-xl blur-md backdrop-blur-xl text-shadow-lg`) and 3D (`perspective-*`, `rotate-y-*`). **Animate with `style`**, lay out with `class`: `style={{ opacity, x, y, scale, rotate, rotateY, width, backgroundColor, color, blur }}` (numbers are px, degrees for rotations). Unsupported classes and keys never crash; they warn with what to use instead.

**Fonts**: only bundled ones or the project's `fonts/`. `font-sans` is IBM Plex Sans (the default, weights 300–700) with Inter for `font-extrabold` and `font-black` (800 and 900, no italics), `font-serif` IBM Plex Serif and `font-mono` Lilex (400 and 700), with italics where they exist. Inter is there by name at every weight, 100–900 (`font-[Inter]`); an upright Inter in `fonts/` replaces it, an italic one adds to it. A missing weight or italic falls back to the nearest with a warning; a variable font draws every weight on its axis (`font-[650]`). Characters the text's font lacks come from any other loaded font except the bundled Inter (name it for ★ ⌘ ①), so an emoji or CJK font in `fonts/` works without naming it. Emoji fonts draw in color if they're CBDT, sbix or COLRv0; COLRv1 ones (Google Fonts' Noto Color Emoji) and SVG-in-OpenType draw blank, which `check` doesn't see.

**Media**: `<video src="clip.mp4" trimStart={4} class="size-full object-cover" />` shows `trimStart + t * playbackRate` of the file (its audio mixes in unless `muted`); `<audio src="music.mp3" volume={v} />` plays while its sequence is active. Place them on the timeline with `<Sequence>`. `volume` may change every frame (fades, ducking); `playbackRate` may not. `img` takes PNG, JPG, WebP, GIF and SVG; inline `<svg>` works too.

## Pitfalls

What `gve check` reports, and the fix:

| Kind | Means | Fix |
|---|---|---|
| `overflow` | Text sticks out of its box, or flow content out of an ancestor with a set size, or off a full-frame box. | Give it room or make it smaller; let text wrap (no `whitespace-nowrap`; `min-w-0` on `flex-1` items); don't fix the height of boxes that hold text. |
| `clipped`, `truncated` | Text cut by an `overflow-hidden` ancestor, or by `truncate`/`line-clamp-*`. | A bigger box, smaller or shorter text. |
| `offscreen`, `partly-offscreen` | Text that never comes onto the canvas; text or a box cut by its edge, holding still. | Check its position, `x`/`y` and width. |
| `overlap` | Two visible text blocks drawn over each other. | Lay them out in a flex row or column with a gap instead of two absolutes. If it's the design (a toast over a header, a fan of cards), put the class `overlap-ok` on the toast or the fan's wrapper: it covers everything inside. Never use it to hide a layout mistake. |
| `contrast` | Text under 3:1 against the solid background behind it. | Lighter text on dark (or darker on light), or a solid backing. |
| `missing-glyph` | Characters no bundled or project font has (most emoji, CJK, Arabic, …): they draw as empty boxes. | Draw them as an `<img>` or SVG shapes, or put a font that has them in `fonts/` (see Fonts). |
| `style`, `asset` | Unknown class or style key; missing image, media or font. | The warning names the replacement or the path. |
| `sequence` (error) | A `<Sequence>` starts after `meta.duration`. | `from`/`duration` are seconds, not frames. |
| `nondeterminism` (error) | Rendering the frames in reverse order gives a different frame, or throws. | Remove module-level state (counters, arrays pushed to, caches keyed by call order). |
| `playback-rate`, `rotated-clip`, `audio-cut`, `slow` | A clip's rate changes; `overflow-hidden` on a rotated box; audio playing at the end; over 25 ms of JS and layout a frame. | Cut into two sequences; clip on an unrotated wrapper; fade `volume` to 0; draw repeating marks as one SVG. |

Not reported, but they bite:
- **Block = flex column.** A `div` without `flex`/`grid` stacks its children and stretches them across. `items-*`, `justify-*` and `gap-*` need `flex` or `grid` on the same element.
- **Paint order is document order**: later siblings paint on top, so put backgrounds first. `z-10`, `-z-10` or `style={{ zIndex }}` reorders an element among its siblings only: to lift something above another `<Sequence>` or container, put the `z-*` on the ancestor that's its sibling. `<TransitionSeries.Sequence>` scenes always stack in order (later on top).
- **Centring an absolute child**: `left-1/2` plus `style={{ x: "-50%" }}`. Text in it wraps at half the parent's width: for a long line use `absolute inset-x-0 flex justify-center`.
- **No variants** (`hover:`, `md:`), CSS transitions or `animate-*`: animate with `t`.
- **Animated numbers** jiggle unless digits are tabular with a fixed decimal count: use `<Counter>`, or `tabular-nums` with `formatAs`.
- **Spaces collapse** like HTML; a span inside a line of text only takes text styles (to move words, make each one a flex item: `splitWords`, `KineticText`).
- `img`, `svg` and `video` sized on one axis (`w-*` or `h-*`) keep their aspect ratio. Sized on both, an `img` stretches to fill the box like CSS: add `object-cover` (crop) or `object-contain` to keep its aspect; a `video` letterboxes (`object-contain`) unless given another `object-*`; an inline `svg` fits inside unless its `preserveAspectRatio` is `none` (stretch) or `xMidYMid slice` (crop). On `img` and `video`, `object-top` or `object-[30%_20%]` picks the part that shows (animate it with `style={{ objectPosition }}`).
- `overflow-hidden` follows `rounded-*`, but on an element with a rotation or 3D turn (its own or an ancestor's, even at 0) it clips to the bounding rectangle: clip on an unrotated wrapper.

## REFERENCE.md

- **Commands**: every flag, what `check` samples, `inspect` flags, render formats and the timing line.
- **Elements and the style prop**: tags, attributes, every `style` key.
- **Styling**: the full Tailwind subset (layout, sizing, borders and radius, color and gradients, text and fonts, shadows, blur, transforms) and what's unsupported.
- **3D**: perspective, `transform-3d`, `backface-hidden`, a flip, a cube and a fan of cards.
- **Time and transitions**, **Animation helpers**, **Motion blur**, **Captions** (SRT cues, narration with music), **Media**.
- **The kit**: notes and helpers beyond `gve.d.ts`. **Equations**: `gve/math`. **Templates.**
- **npm packages**: what loads and what fails. **Performance.** **Errors and warnings.** **Notes file.** **Coming from a web page** (CSS keyframes, fonts, line height). **Coming from Remotion.**
