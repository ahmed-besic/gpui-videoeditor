# Writing videos with GVE

Read this before writing a GVE video. A video is one TSX file: a component that is a **pure function of time**, styled with Tailwind classes. The `gve` binary renders it frame by frame to MP4 with a native GPU renderer (no browser).

## The contract

- `scene.tsx` exports `meta` and a default component. The component runs **once per frame**, in any order, maybe in parallel processes.
- **Seconds everywhere**: `meta.duration`, `useTime()`, `<Sequence from duration>`, `delay`, `trimStart`. Frames only exist for `useFrame()` and `meta.fps`. The one exception: `gve render --range A..B` takes frame numbers (or seconds with a unit: `--range 2s..4s`).
- **No state.** Derive everything from time. `useState`, `useEffect` and `useRef` throw. Don't mutate module-level variables while rendering (module-level constants are fine).
- **Deterministic.** `Math.random()` is seeded per frame (use `random(seed)` for values that must stay put across frames). `Date.now()` is 0. There's no network or filesystem access from scripts.
- Fonts come only from the binary or from the project's `fonts/` folder (`font-[Inter]`). Bundled: IBM Plex Sans (`font-sans`, the default) in weights 300/400/500/600/700, IBM Plex Serif (`font-serif`) and Lilex (`font-mono`) in 400/700, with italics where they exist. A weight that isn't there falls back to the nearest one, with a warning. A variable font file draws every weight on its axis (`font-medium`, `font-[650]`).

```tsx
import { interpolate, useTime } from "gve"

export const meta = { width: 1920, height: 1080, fps: 30, duration: 4 }

export default function Video() {
  const t = useTime() // seconds since the start
  const opacity = interpolate(t, [0, 1], [0, 1], { extrapolateRight: "clamp" })
  return (
    <div class="size-full flex items-center justify-center bg-slate-950 text-white">
      <h1 class="text-8xl font-bold" style={{ opacity, y: (1 - opacity) * 40 }}>Hello</h1>
    </div>
  )
}
```

The default export also receives `{ t, frame, fps, width, height }` as props. `useVideo()` returns `meta`.

## Project layout

```
my-video/
  scene.tsx        the video (any name; pass it to gve)
  fonts/           optional .ttf/.otf/.woff/.woff2 files, used by family name: font-[Inter]
  logo.svg, clip.mp4, music.mp3, words.json, data.csv …   assets, next to the scene
```

Media and image `src` paths are relative to the project folder; imports are relative to the importing file. Nothing outside the project folder can be read. Imports: `"gve"`, `"gve/kit"`, relative `.tsx/.ts/.jsx/.js/.mjs/.cjs` files, `.json` (parsed), `.csv/.srt/.vtt/.txt/.md` (as a string), and npm packages.

### npm packages

DOM-free packages work: `d3-scale`, `d3-shape`, `d3-array`, `d3-interpolate`, `chroma-js`, `date-fns`, `lodash-es`, `simplex-noise`, … Add one with `npm install d3-shape` in the project folder (plus `npm install -D @types/d3-shape` when the package doesn't ship its types, so `tsc` checks it), then `import { line } from "d3-shape"`. Node and npm are only needed to install packages; rendering never runs Node.

- Packages load from the project folder's `node_modules` (pnpm's symlinked layout works), resolved like a bundler: `exports` (and `#…` `imports`) with the `import`, `module` or `default` condition, else `module`, else `main`. Nothing outside the project folder loads, even through a symlink.
- ES modules and CommonJS both work, and run in import order. A CommonJS package's `module.exports` is its default export; the names it visibly assigns (`exports.x = …`, `module.exports = { x, … }`) are also named exports. When a CommonJS package builds its exports some other way (lodash), a named import fails with `Could not find export`: import the default export and read the name from it (`import _ from "lodash"; _.chunk`).
- Packages see the same seeded `Math.random` and frozen `Date` as the scene, and `process.env.NODE_ENV` is `"production"`, as in a bundled build.
- No Node and no browser: a package that imports `fs`, `path`, `node:*`, … or touches `window`, `document` or `Buffer` (or any of `process` beyond `process.env.NODE_ENV`) fails, with an error that names the package and what it needs when it can. Pick a DOM-free package (d3's `d3-selection` and `d3-transition` need the DOM; `d3-scale`, `d3-shape` and friends don't).
- Draw what a package computes with GVE elements, e.g. a d3 path as the `d` of a `<path>` in an inline `<svg>`:

```tsx
import { useTime } from "gve"
import { scaleLinear } from "d3-scale"
import { area, curveMonotoneX } from "d3-shape"

export const meta = { width: 1280, height: 720, fps: 30, duration: 3 }

const data = [3, 7, 4, 9, 6, 12, 10]
const x = scaleLinear().domain([0, data.length - 1]).range([0, 1080])
const y = scaleLinear().domain([0, 12]).range([520, 0])
const shape = area<number>().x((_, i) => x(i)).y0(520).y1((v) => y(v)).curve(curveMonotoneX)

export default function Video() {
  const shown = Math.min(1, useTime() / 2) // reveal left to right over 2 s
  return (
    <div class="size-full flex items-center justify-center bg-slate-950">
      <div class="w-[1080px] h-[520px]">
        <div class="h-full overflow-hidden" style={{ width: 1080 * shown }}>
          <svg viewBox="0 0 1080 520" class="w-[1080px] h-[520px]">
            <path d={shape(data) ?? ""} fill="#38bdf8" />
          </svg>
        </div>
      </div>
    </div>
  )
}
```

## The work loop

1. Start: `gve new my-video --template explainer` (or `blank`, `vertical-short`, `product-launch`, `data-story`). It writes the scene, this guide, `gve.d.ts` and a `tsconfig.json`, so `tsc -p my-video` type-checks the scene.
2. Check: `gve check scene.tsx`. Fix everything it reports; it exits 1 on errors.
3. Look: `gve sheet scene.tsx -o /tmp/sheet.png`, then open the PNG: the whole video in one image. Zoom in with `gve frame scene.tsx --t 2.5 -o /tmp/f.png` at the times that look wrong.
4. Measure instead of guessing: `gve inspect scene.tsx --t 2.5` lists every box with its position and what's wrong with it.
5. Repeat 2–4 until `gve check` is clean and the sheet looks right. Then render: `gve render scene.tsx -o out.mp4`.

### Commands

Every command takes `--json` for machine-readable output on stdout, and `--help` (`gve help [command]`) for its usage. Times are seconds (`2.5` or `2.5s`).

| Command | What it does |
|---|---|
| `gve new <dir> [--template NAME]` | A project folder from a template (default `blank`). The folder must be new or empty. |
| `gve check <scene>` | Lays out frames every 0.5 s, plus each sequence's first and last frame and the last frame, and reports each problem once: what, where (`scene.tsx:line:col` or an element path, and the time) and how to fix it. Exit 1 on errors. |
| `gve sheet <scene> [--every 1s \| --at 0,1.5,3] [--cols N] [--width PX] [-o sheet.png]` | A contact sheet: frames in a grid, each labelled with its time and the active sequences' names. By default about 12 frames spread over the video plus each top-level sequence's start; tiles are 480 px on their long side. `--at` times must be inside the video. |
| `gve frame <scene> --t T [-o frame.png] [--scale 0.5] [--transparent] [--motion-blur [S]] [--shutter DEG]` | One frame as a PNG. `--scale 0.5` renders it at half size, faster. |
| `gve inspect <scene> --t T` | The laid-out boxes as a tree: path, `x,y w×h` in video px after transforms (the box it paints in), text, and flags. |
| `gve render <scene> [-o out.mp4] [--range A..B \| --range 2s..4s] [--quality …] [--preset …] [--format …] [--motion-blur [S]] [--shutter DEG]` | The video. `--quality draft` for quick previews; `--preset slow` (any x264 preset) trades encode time for a smaller mp4 at the same quality; `--range` in frames, or seconds with a unit; `--format mov-prores4444\|webm-vp9-alpha\|png-seq\|gif` for alpha (`gve frame --transparent` for a transparent PNG); `--motion-blur` (see Motion blur). |
| `gve probe <media>` | A media file's duration, video size and fps, and audio: for timing cuts against real footage. |
| `gve types [-o gve.d.ts]` | Writes the type declarations again (after updating `gve`). |

`gve check` reports:
- **Errors** (exit 1): the scene doesn't load (syntax, imports, `meta`); a frame throws (with the source line); a frame can't be drawn (a missing video or audio file, a shared media key); a `<Sequence>` that starts after `meta.duration` (usually frames written where seconds belong); **nondeterminism**: a time rendered again in a fresh scene gives a different tree (module-level state).
- **Warnings**:
  - `style` and `asset`: unknown classes and style keys; missing images and SVGs; fonts that aren't there.
  - `overflow`: text whose lines stick out of its box; anything laid out in flow that sticks out of the nearest ancestor with a set size (`w-*`, `h-*`, `size-*`) along that axis; a full-frame box with more content than room (it runs off the canvas). Absolutely positioned boxes and their content are placed on purpose and don't count.
  - `clipped`: text partly cut by an `overflow-hidden` ancestor. `truncated`: text cut short by `truncate` or `line-clamp-*`.
  - `offscreen` / `partly-offscreen`: text off the canvas, and unrotated, unscaled boxes cut by its edge (a background that bleeds past every edge is fine).
  - `overlap`: two visible text blocks drawn over each other (not while a transition shows two scenes).
  - `contrast`: text below 3:1 against a solid background behind it (an opaque ancestor background, with translucent ones composited over it; skipped over gradients, images and video).
  - `playback-rate` (a media key whose rate changes), `rotated-clip` (`overflow-hidden` on a rotated or 3D-turned element clips to its bounding box), `audio-cut` (audio still playing when the video ends), `slow` (JS and layout over 25 ms a frame).
- Only the outermost box with a problem is reported; what's inside it follows from it. Offscreen, clipped, overlap and contrast problems must stay put (the same in two samples about 0.5 s apart), so text sliding in or out, rolling digits, reveals and fades aren't reported. Overflow and truncation are relative to their box, so they're reported at once, even under a camera move.

`gve inspect` flags: `offscreen` (entirely outside the canvas), `partly-offscreen`, `clipped` (partly cut by an ancestor's `overflow-hidden`), `hidden` (entirely hidden by one), `truncated` (text cut short by `truncate` or `line-clamp-*`), `overflow` (as above), `zero-size`, `transparent` (opacity 0, its own or an ancestor's), `rotated-clip`. Bounds are the box each element paints in after transforms (for a rotated or 3D-turned box, the axis-aligned bounds of its projected corners); `transparent` also marks an element whose back faces the viewer under `backface-hidden`. The JSON always has every key: `name`, `text` (`null` when absent), `flags` and `children` (`[]`).

```
$ gve check scene.tsx
warning[overflow] t=0.00s #card > text[0] "Revenue grew forty percent across every region this year"
  text sticks out 80px past the bottom of #card, which has a set size
  fix: give it more room or make it smaller; let text wrap (no whitespace-nowrap; min-w-0 on flex items), and don't fix the height of boxes that hold text
scene.tsx: 0 errors, 1 warning in 5 frames (0.00–1.97s)

$ gve inspect scene.tsx --t 1
t=1.00s on 640×360: x,y w×h in video px, after transforms
div[0] 0,0 640×360
  #card 200,140 240×80
    text[0] 216,156 208×128 [overflow] "Revenue grew forty percent across every region t…"
```

`gve render` ends with one line of timings, averaged per frame: `frames=… total=…s (… fps) gpu=… | per frame ms: js=… layout+paint=… gpu+readback=… convert=… pipe_write=…`. `gpu` is the adapter and backend that drew the frames (`--json`: `gpu`); `llvmpipe` means software rendering. `js` and `layout+paint` are what your scene costs: aim for ≤ 3 ms for the two together at 1080p.

## Elements

| Element | Notes |
|---|---|
| `div` and every block tag (`p`, `h1`…`h6`, `section`, `ul`, `li`, …) | Rendered as `div`. |
| `span`, `b`/`strong`, `i`/`em`, `code` | Inline text runs inside a text block: color, weight, italic, decoration, background, family. |
| `img src` | PNG, JPG, WebP, GIF, SVG. `object-cover`/`object-contain`. |
| `svg` (inline) | Any SVG markup (`path`, `circle`, `linearGradient`, `pattern`, `text`, …), rasterized as one image. Size it with `class`. `currentColor` is the text color. React-style attribute names (`strokeWidth`) or raw ones (`viewBox`). |
| `video src` | `trimStart`, `playbackRate`, `volume`, `muted`, `class` (`object-cover`). |
| `audio src` | `trimStart`, `playbackRate`, `volume`. Plays while its sequence is active. Not drawn. |

Every element takes `class` (or `className`), `style`, `id`, `key`. Other tags (`canvas`, `input`, …) are errors.

`style` overrides classes. Keys are camelCase; numbers are px (degrees for `rotate`, `rotateX`, `rotateY`, `rotateZ`): `opacity`, `x`, `y` (translate; `"50%"` is of the element's own size), `rotate`, `scale`, `scaleX`, `scaleY`, `originX`, `originY`, `rotateX`, `rotateY`, `rotateZ`, `translateZ`, `perspective` (px or `"none"`), `perspectiveOrigin` (`"50% 0%"`, `"top left"`), `backfaceVisibility` (`"hidden"`), `width`, `height`, `left`, `top`, `right`, `bottom`, `backgroundColor`, `color`, `borderColor`, `fontSize`, `fontWeight`, `letterSpacing`, `lineHeight`, `borderRadius` (1–4 lengths, like CSS), `borderTopLeftRadius` (and the other three corners), `borderWidth`, `padding*`, `margin*`, `gap`, `columnGap`, `rowGap`, `boxShadow`, `textShadow` (CSS syntax), `blur`, `backdropBlur` (px, the CSS `blur()` length). Animate with `style`; lay out with `class`.

## Styling: Tailwind v4, the useful subset

Supported: flex and grid (`flex`, `flex-col`, `items-*`, `justify-*`, `gap-*`, `grid-cols-*`, `col-span-*`), `absolute`/`relative` with `inset-*`/`top-*`/…, sizes (`w-*`, `h-*`, `size-*`, `min-*`, `max-*`, `aspect-*`), `p-*`/`m-*` (negative too), `rounded-*` (per side or corner: `rounded-t-*`, `rounded-tl-*`, `rounded-s-*`, `rounded-ee-*`…), `border-*`, `shadow-*`, `opacity-*`, `overflow-hidden`, `bg-*` colors, `bg-linear-to-*`/`bg-linear-[135deg]` with `from-*`/`via-*`/`to-*` (positions like `via-30%`) or up to four listed stops (`bg-linear-[90deg,#f00,#0f0_30%,#00f]`, also `bg-[linear-gradient(…)]`), `bg-radial`/`bg-radial-[at_25%_25%]` with the same stops (a glow: `bg-radial from-sky-400/60 to-transparent`), `text-*` (size, color, alignment), `font-*` (weight, family), `tabular-nums`/`proportional-nums`, OpenType features (`font-features-['ss01','cv11']`, `[font-feature-settings:'cv11'_0]`), `leading-*`, `tracking-*`, `uppercase`, `italic`, `underline`, `truncate`, `line-clamp-*`, `whitespace-nowrap`, `text-balance` (rows of even length, for text of up to 6 rows), `object-*`, `translate-*`, `rotate-*`, `scale-*`, `origin-*`, 3D (below), `blur-*`, `backdrop-blur-*`, `text-shadow-*` (v4.1 sizes, `text-shadow-<color>`, `/opacity`). Arbitrary values (`w-[740px]`, `bg-[#0b0b0d]`, `text-[200px]`) and opacity modifiers (`bg-black/50`) work. 1rem = 16px; spacing unit = 4px.

### 3D: perspective, rotate-x/y, flips and cubes

Like CSS: the **parent** sets the viewer with `perspective-*` (`dramatic` 100px, `near` 300px, `normal` 500px, `midrange` 800px, `distant` 1200px, `perspective-[900px]`, `none`) and `perspective-origin-*` (`top-left`, …, `[25%_75%]`); a child turns with `rotate-x-*` / `rotate-y-*` (degrees, negative too, `rotate-y-[0.25turn]`) and moves with `translate-z-*` (spacing scale or `[40px]`). Without a parent's perspective, a turn only narrows the element (no foreshortening). Positive `rotate-y` turns the right side away; positive `rotate-x` tips the top away. As in Tailwind, `rotate-x-*`, `rotate-y-*` and `rotate-z-*` apply in that order after `translate`, `rotate` and `scale`, about `origin-*`: so `rotate-z-*` isn't `rotate-*` (after `scale-x-200` it shears; with `rotate-45` it adds up to 90°).

```tsx
<div class="perspective-[1000px]">            {/* the viewer */}
  <div class="relative size-64 transform-3d" style={{ rotateY: 180 * p }}>   {/* the card */}
    <div class="absolute inset-0 backface-hidden bg-white">Front</div>
    <div class="absolute inset-0 backface-hidden rotate-y-180 bg-indigo-600">Back</div>
  </div>
</div>
```

- `transform-3d` keeps an element's children in its 3D space, so their turns continue its own (cards with two faces, cubes); without it (`transform-flat`, the default) its children are drawn flat on its plane, as in CSS.
- `backface-hidden` hides an element while its back faces the viewer. That's how a card shows one face at a time, and how a cube hides its far sides.
- **No depth sorting**: inside `transform-3d`, later siblings still paint on top. Hide back faces with `backface-hidden` (then a card or a cube needs no sorting) or order the faces yourself.
- What's behind the viewer (a plane tipped through the camera, or `translate-z` past the perspective distance) isn't drawn.
- `overflow-hidden` on a turned element clips to its projected box's bounds, like on a rotated one (`rotated-clip`). Text on a turned element is drawn grayscale, like rotated text.
- Transitions: `flip()` is a perspective card flip, `cube()` turns the scenes like the sides of a cube.

Gotchas:
- **Block = flex column.** A `div` without `flex`/`grid` stacks its children top to bottom and stretches them across. `items-*`, `justify-*` and `gap-*` need `flex` (or `grid`) on the same element.
- **Paint order is document order.** No `z-index`: later siblings paint on top. Put backgrounds first.
- **No variants** (`hover:`, `md:`, `dark:`), no CSS transitions or `animate-*`: animate with `t`.
- **Gradients have at most four stops.** Radial ones are CSS's default ellipse (no `circle` or sizes); no conic.
- **Clips are rectangles.** `overflow-hidden` clips to the box, ignoring rounded corners and rotation.
- **Animated numbers**: use `tabular-nums` and a fixed decimal count (`formatAs` from `gve/kit`), or use `<Counter>`, which does both and keeps its width. Otherwise digits change width every frame and the row around them jiggles.
- **Spaces collapse** like HTML. Use ` ` (non-breaking space) to keep runs of spaces.
- `img`, `svg` and `video` keep their aspect ratio like in a browser: insets alone don't stretch them. Set `w-*` and `h-*` (with `object-cover`) to fill a box.
- In a flex row, give `flex-1` items `min-w-0` so long text wraps instead of widening them.
- A span inside a line of text only takes text styles; to move words independently, make each word a flex item (see `splitWords`, `KineticText`).
- **Blur costs a pass.** `backdrop-blur-*` copies and blurs what's under the box (about 3.5 ms a frame at 1080p on the software GPU for a 600×300 `backdrop-blur-xl` card); `blur-*` draws the element and its children offscreen first (about 15 ms a frame for a full-screen `blur-xl`). Prefer `backdrop-blur` on small regions, blur the smallest element that works, and drop the class (or set `blur: 0`) when it isn't visible. Static text shadows are cheap (one more sprite per glyph per shadow); an animated shadow blur re-blurs its glyphs every few frames (under 1 ms a frame for a 160 px title at 1080p).
- A blurred element is clipped after it's blurred, and its opacity applies to it as a whole. A rotated `backdrop-blur` box blurs what's under its bounding box, so colors just outside a rotated card's corners can tint them.
- No other filters, blend modes or non-rectangular masks in v1.

Unsupported classes and style keys never crash: each prints a warning that says what to use instead.

## Time structure

All from `"gve"`. Inside any of them, `useTime()` restarts at 0.

| API | What it does |
|---|---|
| `<Sequence from={2} duration={3}>` | Shows its children from 2 s to 5 s. Children may be a function `(t) => …`. Lays out as a full-frame layer (`absolute inset-0`); put positioned content inside it. |
| `<Series>` + `<Series.Sequence duration offset>` | Back-to-back sequences; a negative `offset` overlaps the previous one. |
| `<Loop duration={1.5} times={3}>` | Repeats its children. |
| `<TransitionSeries>` | Like `Series`, with `<TransitionSeries.Transition presentation timing />` between sequences. Each transition overlaps its neighbours, so it shortens the total by its duration. |
| `<Transition in={…} out={…}>` | One element that transitions in when its sequence starts and out when it ends. |

Presentations: `fade()`, `slide({ direction: "from-left" | "from-right" | "from-top" | "from-bottom", mode: "push" | "cover" })`, `wipe({ direction })`, `zoom({ from, to })`, `flip({ direction, perspective })` (a card flip in perspective, as in Remotion), `cube({ direction, perspective })` (the scenes turn like the sides of a cube; `perspective` defaults to 1000 px for both). Timings: `linearTiming({ duration, easing })`, `springTiming({ config, duration })`. These match Remotion's semantics: `fade()` only fades the entering scene in; `slide()` pushes the exiting scene out.

**Scenes over a shared background** (transparent scenes on one `<Background>`): use `fade({ shouldFadeOutExitingScene: true })` and `slide` in push mode, or give each scene its own opaque background. Otherwise `fade()` and `slide({ mode: "cover" })` show both scenes at once, then cut.

```tsx
import { Easing, fade, linearTiming, slide, TransitionSeries } from "gve"

export const meta = { width: 1280, height: 720, fps: 30, duration: 5.5 }

const timing = linearTiming({ duration: 0.5, easing: Easing.inOut(Easing.cubic) })

export default function Video() {
  return (
    <div class="size-full bg-slate-950 text-white text-7xl font-bold">
      <TransitionSeries>
        <TransitionSeries.Sequence duration={2} class="flex items-center justify-center">One</TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={slide({ direction: "from-right" })} timing={timing} />
        <TransitionSeries.Sequence duration={2} class="flex items-center justify-center">Two</TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={fade({ shouldFadeOutExitingScene: true })} timing={timing} />
        <TransitionSeries.Sequence duration={2.5} class="flex items-center justify-center">Three</TransitionSeries.Sequence>
      </TransitionSeries>
    </div>
  )
}
```

## Animation helpers

All pure, from `"gve"`:
- `interpolate(t, [0, 1], [0, 100], { easing, extrapolateLeft, extrapolateRight })`: piecewise linear; extrapolation `"extend"` (default), `"clamp"`, `"identity"`, `"wrap"`. **Clamp** when the value must stop.
- `interpolateColors(t, [0, 2], ["#ff0055", "#0055ff"])`.
- `spring({ t, delay, from, to, config: { damping, stiffness, mass, overshootClamping } })`: closed form, starts at rest at `delay` seconds.
- `Easing.linear | quad | cubic | sine | expo | circ | back(s) | elastic(b) | bounce | bezier(x1, y1, x2, y2)`, wrapped by `Easing.in/out/inOut(...)`.
- `stagger(index, each, start)`: `start + index * each` seconds.
- `random(seed)`, `noise2D(seed, x, y)`, `noise3D(seed, x, y, z)`: deterministic.
- Text: `splitWords(text, (word, i) => props)`, `splitChars(text, (char, i) => props)`, `typewriter(text, t, { cps })`. CSV: `parseCSV(text, { numbers: true })`.

```tsx
import { Easing, interpolate, noise2D, splitWords, spring, useTime } from "gve"

export const meta = { width: 1280, height: 720, fps: 30, duration: 3 }

export default function Video() {
  const t = useTime()
  const pop = spring({ t, delay: 0.2, config: { damping: 12 } })
  const drift = noise2D("card", t * 0.5, 0) * 20
  return (
    <div class="size-full flex flex-col items-center justify-center gap-12 bg-slate-950 text-white">
      <div class="size-40 rounded-3xl bg-sky-400" style={{ scale: pop, y: drift }} />
      <div class="flex flex-wrap text-6xl font-bold">
        {splitWords("Every frame from t", (_, i) => {
          const p = interpolate(t, [0.5 + i * 0.12, 0.9 + i * 0.12], [0, 1], { easing: Easing.out(Easing.cubic), extrapolateLeft: "clamp", extrapolateRight: "clamp" })
          return { style: { opacity: p, y: (1 - p) * 30 } }
        })}
      </div>
    </div>
  )
}
```

## Motion blur

Fast motion strobes without it: a rolling `<Counter>`'s last digit, a `slide()` push, a whip pan, a spin. Turn it on per scene, or per render:

```tsx
export const meta = { width: 1920, height: 1080, fps: 30, duration: 10, motionBlur: { samples: 8, shutter: 180 } }
```

`gve render scene.tsx --motion-blur` (8 samples, 180°), `--motion-blur 16`, `--shutter 90`; `gve frame` takes the same flags. They override `meta.motionBlur`, and `--motion-blur 1` turns it off. Each frame is the average, in linear light, of `samples` renders spread over the shutter, which opens at the frame's time and stays open for `shutter / 360` of a frame, like a film camera's: at 180° something moving 300 px/s at 30 fps moves 5 px while it's open, a smear of about 4.4 px with 8 samples (the last is at 7/8 of the shutter). Time moves on between the renders, but what shows (sequences, loops, transitions), `useFrame()` and `Math.random()` follow the frame, so cuts stay hard. Animate with `useTime()` (seconds) to get blur: `useFrame()` is per output frame, so motion driven by it doesn't blur.

- Cost: a moving frame costs about `samples` frames. Frames where nothing moves (the subframes' trees are all the same) render once, so held shots are free; audio doesn't count as moving.
- Previews skip it: `gve sheet`, `gve check`, `gve inspect` and Studio show sharp frames. Look at a blurred frame with `gve frame --t T --motion-blur`.
- More samples make smoother smears (fewer visible copies at high speed); 8 suits most motion, 16 for very fast spins. A wider shutter blurs more; 360° leaves no gap between frames.

## Captions

`<Captions words={words} look="karaoke" />` from `"gve"`. `words` is `{ text, start, end }[]` in seconds relative to the enclosing sequence (a transcriber's word timestamps; or `cuesToWords(parseSRT(srt))` / `parseVTT`). Looks: `karaoke` (current word colored), `pop`, `line`, `box` (current word on a pill), `typewriter`. Pages split at `maxChars` (default 32), `maxWords` and pauses longer than `maxGap` (default 0.6 s). Defaults: big bold white text centered near the bottom; override with `class` (`bottom-[20%] text-5xl gap-x-3`) and `highlightClass`. Keep `words` a module-level constant (pages are cached per array).

```tsx
import { Captions, cuesToWords } from "gve"

export const meta = { width: 1080, height: 1920, fps: 30, duration: 4 }

const words = cuesToWords([
  { start: 0.2, end: 1.6, text: "Captions come from" },
  { start: 1.9, end: 3.6, text: "word timestamps." },
])

export default function Video() {
  return (
    <div class="size-full bg-indigo-950">
      <Captions words={words} look="box" maxGap={0.25} class="bottom-[25%] text-7xl" highlightClass="bg-fuchsia-600" />
    </div>
  )
}
```

## Media

- `<video src="clip.mp4" trimStart={4} playbackRate={1} volume={0.8} class="size-full object-cover" />`: the frame shown is `trimStart + t * playbackRate`, where `t` is the enclosing sequence's time. Put the clip in a `<Sequence>` to place it on the timeline. Its audio is mixed in unless `muted`.
- `<audio src="music.mp3" volume={…} />` plays while its sequence is active.
- **`playbackRate` is constant per clip.** For a speed change, cut into two sequences with matching `trimStart`.
- **`volume` is sampled every frame**, so any function of `t` works: fades, ducking under a voiceover.
- Give two copies of the same file in one sequence different `key`s.

```tsx
import { interpolate, Sequence, useTime } from "gve"

export const meta = { width: 1280, height: 720, fps: 30, duration: 3 }

const clamp = { extrapolateLeft: "clamp", extrapolateRight: "clamp" } as const

export default function Video() {
  const t = useTime()
  // Music at 0.8, ducked to 0.2 while the clip (and its sound) plays.
  const music = interpolate(t, [0, 0.2, 0.4, 2.5, 2.8], [0.8, 0.8, 0.2, 0.2, 0.8], clamp)
  return (
    <div class="size-full bg-slate-900">
      <audio src="tone.wav" volume={music} />
      <Sequence from={0.2} duration={2.5}>
        <video src="clip.mp4" trimStart={0.5} class="absolute left-[10%] top-[10%] w-[80%] h-[80%] rounded-2xl object-cover" />
      </Sequence>
    </div>
  )
}
```

## The kit: `gve/kit`

Ready-made components built from the same API. Each reads time from its enclosing sequence, takes `delay` (seconds) where it animates in, and takes `class` to override its defaults (dark theme, sized for 1080p).

| Component | Key props |
|---|---|
| `TitleCard` | `title`, `subtitle?`, `eyebrow?`, `delay?`, `titleClass?`, `subtitleClass?`. Full-frame; lines rise in one after another. |
| `LowerThird` | `name`, `role?`, `accentClass?`. Wipes in when its sequence starts, out when it ends. |
| `KineticText` | `text`, `by: "word" \| "letter"`, `effect: "rise" \| "fade" \| "pop"`, `stagger?`, `delay?`. Wraps like text; align with `justify-start`. |
| `LogoReveal` | `src?` or children (inline `<svg>`), `title?`, `logoClass?`, `delay?`. |
| `Callout` | `x`, `y`, `width`, `height` (px in the positioned parent), `label?`, `side: "top" \| "bottom"`, `color?`, `delay?`. A box draws itself around a region, then a tag appears. |
| `BarChart` | `data: { label, value }[]`, `format?`, `max?`, `highlight?` (index), `barClass?`, `highlightClass?`, `duration?`, `stagger?`, `tickCount?`. Fills its parent's width; height via `class` (`h-[600px]`). |
| `LineChart` | `data`, `width?`, `height?` (plot px), `min?`, `max?`, `color?`, `area?`, `format?`, `duration?`, `callout?: { index, label, color? }`. Draws left to right with a value tag on its head; `callout` circles one point once drawn. |
| `Counter` | `value`, `from?`, `duration?`, `easing?`, `mode: "count" \| "roll"`, plus `NumberFormat`: `decimals`, `prefix`, `suffix`, `separator`, `compact` (`1.2M`). `count` changes digits smoothly; `roll` is an odometer whose digits roll (down when `from > value`). Both keep the final width and decimals, so nothing around them moves. |
| `ProgressBar` | `value?` (0–1) or fills over `duration?` (default: the whole video) from `delay?`; `barClass?`. |
| `CodeBlock` | `code`, `lang: "ts" \| "js" \| "json" \| "bash"`, `title?`, `typewriter?: boolean \| cps`, `lineNumbers?`. |
| `Background` | `preset: "gradient" \| "grid" \| "dots"`, `colors?: [hex, hex]`, `accent?`, `cell?`, `speed?`. Put it first. |

Helpers: `formatNumber(n, format)`, `formatAs(n, target, format)` (with `target`'s unit and decimals, for counting), `axisLabels(ticks, format)`, `ticks(min, max, count)` (nice axis values), `scaleLinear(domain, range)`, `tokenize(code, lang)`.

```tsx
import { Sequence } from "gve"
import { Background, BarChart, Counter, LowerThird, TitleCard } from "gve/kit"

export const meta = { width: 1920, height: 1080, fps: 30, duration: 8 }

export default function Video() {
  return (
    <div class="size-full text-white">
      <Background preset="grid" />
      <Sequence duration={3}>
        <TitleCard eyebrow="Q4 report" title="A record quarter" subtitle="Sample data" />
      </Sequence>
      <Sequence from={1} duration={2}>
        <LowerThird name="Ada Lovelace" role="Head of Data" />
      </Sequence>
      <Sequence from={3} class="flex flex-col gap-10 p-24">
        <div class="flex gap-24">
          <Counter value={2_400_000} prefix="$" compact class="text-9xl text-emerald-400" />
          <Counter value={12_345} mode="roll" duration={2} class="text-9xl" />
        </div>
        <BarChart data={[{ label: "Q1", value: 1.2 }, { label: "Q2", value: 1.6 }, { label: "Q3", value: 1.9 }, { label: "Q4", value: 2.4 }]} format={{ prefix: "$", suffix: "M", decimals: 1 }} highlight={3} delay={0.5} class="h-[520px]" />
      </Sequence>
    </div>
  )
}
```

## Templates

`gve new <dir> --template NAME`, then edit. Each renders as is and checks clean.

| Template | Format | What's in it |
|---|---|---|
| `blank` | 16:9, 4 s | A title and subtitle that rise in over a dark gradient. |
| `explainer` | 16:9, 19 s | Title → three points with icons → bar chart → outro; karaoke captions from `words.json`. |
| `vertical-short` | 9:16, 13 s | Popping hook, three quick beats, CTA, boxed captions, progress bar; safe margins for platform UI. |
| `product-launch` | 16:9, 16 s | Logo reveal → feature slides (callout, chart, code) → CTA. |
| `data-story` | 16:9, 16 s | Charts and totals computed from `data.csv`, a callout on the peak. |

## Errors and warnings

- **Errors stop the frame** and point at your source: `TypeError: cannot read property 'map' of undefined at Video (scene.tsx:6:84)`, followed by the line with a caret. Syntax errors look the same. Fix the line it names.
- **Warnings don't stop anything.** Each names the element and the input: `warning: div[0] > div[2]: z-10: z-index isn't supported; later siblings paint on top`. The path counts element children from the root (`#id` if the element has one, so add `id`s to find things quickly). Treat every warning as a bug: the frame isn't what you wrote.
- A frame renders the same every time. If something looks wrong only sometimes, look for module-level state.

## Performance

- Thousands of nodes per frame are slow (each one is laid out and painted). Draw repeating marks (dots, grids, noise) as **one** inline SVG with a `<pattern>`, and move it with `style={{ x, y }}`.
- An inline SVG whose markup doesn't change is rasterized once and cached; one whose markup changes every frame is rasterized every frame. Animate an SVG's position, opacity or clip box (a wrapping `div` with `overflow-hidden`) rather than its attributes when you can.
- Images and video frames are cheap; very large text blocks are not.
- Every `blur-*` and `backdrop-blur-*` element adds offscreen passes each frame (see the gotchas); frames without them pay nothing.

## Coming from Remotion

- **Seconds, not frames.** `useTime()` instead of `useCurrentFrame()`; `from`, `duration`, `delay` are seconds. `spring({ t })` takes seconds.
- `class` and Tailwind instead of CSS-in-JS; the `style` keys are `x`, `y`, `scale`, `rotate`, `rotateX`, `rotateY`, `rotateZ`, `translateZ` (not `transform`); `perspective` goes on the parent.
- `<Sequence>`, `<Series>`, `<Loop>`, `<TransitionSeries>`, `interpolate`, `spring`, `Easing`, `fade`, `slide`, `wipe` behave like Remotion's (slide pushes, `fade()` only fades in).
- `<video>`/`<audio>` instead of `<OffthreadVideo>`/`<Audio>`; `trimStart` in seconds; volume as a value computed from `t`, not a callback.
- No `useState`, `useEffect`, `delayRender`, `staticFile` or `<Img>`: there is nothing to wait for; paths are project-relative.
- `<AbsoluteFill>` exists: `absolute inset-0 flex flex-col`, plus your classes.
