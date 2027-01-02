# GVE reference

Everything `AGENTS.md` leaves out, by topic. API signatures, defaults and examples for `gve`, `gve/kit` and `gve/math` are in `gve.d.ts`; this file covers what the types don't say.

## Commands

`gve help <command>` (or `gve <command> --help`) prints a command's flags with their meanings. Every command takes `--json` (machine-readable, on stdout). Times are seconds (`2.5` or `2.5s`).

- `gve check <scene>` lays out frames every 0.5 s, plus each sequence's first and last frame and the video's last frame, and reports each problem once: what, where (the time, the `scene.tsx:line:col` of the element's JSX or the error, and the element's path) and a fix. Exit 1 on errors.
  - The line is where the element is written, in whichever project file that is; text has the line of the element it's in. What a `gve`, `gve/kit` or `gve/math` component draws has the line where you use the component. The path tells apart elements written once and drawn many times (`.map`). In `--json`, the line is `source` (`null` when there's none) and the path is `at`; for an error in your code both are its line.
  - **Errors**: the scene doesn't load (syntax, imports, `meta`); `size`: an odd `meta` width or height, which mp4 can't encode; a frame throws (with the source line); a frame can't be drawn (a missing video or audio file, a shared media key); a `<Sequence>` that starts after `meta.duration`; nondeterminism (rendering the same times in reverse order, in a fresh scene, gives a different tree or throws).
  - **Warnings**: `style`, `asset`, `overflow`, `clipped`, `truncated`, `offscreen`, `partly-offscreen`, `overlap` (not between the two scenes of a running `TransitionSeries` transition, nor for text in an `overlap-ok` element or under an opaque background color or gradient that fills the canvas), `contrast`, `missing-glyph` (characters no bundled or project font has; not in text inside an inline `<svg>`), `playback-rate`, `rotated-clip`, `audio-cut`, `slow` (JS and layout over 25 ms a frame), `notes-file` (the notes file isn't valid; see Notes file).
  - **Notes**: each open note in the notes file, kind `note` with its `id`, `t`, `until` (only on a section note), `at` (the element path or `null`) and `message`. The text output gives a section note's range: `t=3.00–5.00s`. Notes never fail `check`; the summary counts them.
  - `overflow` counts text that sticks out of its box, anything laid out in flow that sticks out of the nearest ancestor with a set size (`w-*`, `h-*`, `size-*`) along that axis, and a full-frame box with more content than room. Absolutely positioned boxes are placed on purpose and don't count.
  - `offscreen` covers text and unrotated, unscaled boxes cut by the canvas edge (a background that bleeds past every edge is fine). `contrast` is WCAG, against an opaque ancestor background with translucent ones composited over it; skipped over gradients, images and video.
  - Only the outermost box with a problem is reported. Offscreen, clipped, overlap and contrast problems must hold still (the same in two samples about 0.5 s apart), so text sliding in or out, rolling digits, reveals and fades aren't reported. Offscreen text is reported only if no sample has it on the canvas: waiting off the edge to slide in, or staying out afterwards, is fine. Overflow and truncation are relative to their box, so they're reported at once, even under a camera move.
  - An element without an `id` is known by its path, so a row that shifts when a sibling appears before it is reported again at its new path. An `id` (``id={`row-${row.name}`}``; a `key` doesn't count) keeps it one warning:

    ```
    # no id
    warning[contrast] t=0.00s scene.tsx:9:7 div[0] > div[0] > div[0] > text[0] "M"
    warning[contrast] t=1.00s scene.tsx:9:7 div[0] > div[0] > div[1] > text[0] "M"
    # id="row-m"
    warning[contrast] t=0.00s scene.tsx:9:7 #row-m > text[0] "M"
    ```
- `gve inspect <scene> --t T` prints the laid-out tree: path, `x,y w×h` in video px of the box each element paints in after transforms (for a rotated or 3D-turned box, the axis-aligned bounds of its projected corners), text, the line of its JSX (as in `check`), and flags: `offscreen`, `partly-offscreen`, `clipped`, `hidden` (entirely hidden by an `overflow-hidden` ancestor), `truncated`, `overflow`, `zero-size`, `transparent` (opacity 0, or its back faces the viewer under `backface-hidden`), `rotated-clip`. The JSON always has every key: `source`, `name`, `text` (`null` when absent), `flags`, `children` (`[]`); siblings are in paint order. `T` must be inside the video.
- `gve sheet <scene> [--every 1s | --at 0,1.5,3] [--cols N] [--width PX] [-o sheet.png]`: by default about 12 frames spread over the video plus each top-level sequence's start; tiles 480 px on their long side. `--width` is each tile's width, not the sheet's: `--width 400 --cols 4` makes a sheet 1688 px wide. `--at` times must be inside the video. A frame that throws or can't be drawn is an error tile; the sheet is still written, the tile's JSON has an `error` (`message`, `at` as in `check`) and the command exits 1.
- `gve frame <scene> --t T [-o frame.png] [--scale 0.5] [--transparent] [--motion-blur [S]] [--shutter DEG]`: one frame as a PNG. `T` must be inside the video.
- `gve render <scene> [-o out.mp4] [--range A..B] [--quality draft|standard|high|lossless] [--preset slow] [--encoder cpu|gpu] [--format …] [--motion-blur [S]] [--shutter DEG]`.
  - `--quality draft` is for judging timing, layout, text and motion while the scene is still changing. It lays out exactly like the finished video and draws less: 540 px on the shorter side, at most 30 frames a second (20 without a GPU) and no motion blur, unless `--motion-blur` asks for it. Hairlines look thicker and text under about 16 px gets hard to read: look at those with `gve frame`. `--range` and `--format` work as usual, but a draft's PNGs count up from the range's start: with fewer frames a second, their numbers aren't the scene's.
  - The other qualities set x264's constant quality (CRF, lower is better) and preset, the same on Linux and macOS: `standard` (the default) CRF 18 `veryfast`, `high` CRF 16 `veryfast` (both with a coarser motion search, `subme=1:me=dia`, which suits drawn frames), `lossless` RGB CRF 0 `ultrafast`. None aims for a bitrate, so the size follows the content.
  - `--preset` is any x264 preset (`ultrafast`…`veryslow`, `placebo`): slower gives a smaller mp4 at the same quality. Pass `--preset slow` when the size matters more than the wait. 102 s of the templates at 1080p take 18 MB with x264's `standard` and 24 MB with `high`.
  - `--encoder cpu|gpu`: on Linux, an Intel GPU encodes `standard` and `high` mp4s itself, which takes less time for the same quality; it needs `/dev/dri/renderD128` and Intel's media driver (`intel-media-va-driver-non-free` on Debian and Ubuntu), or x264 does it. `cpu` always uses x264. `gpu` also tries NVIDIA's and AMD's encoders, and drafts. `gpu_encoder` in `--json` says what encoded (`null`: x264).
  - `--format mp4|mov-prores4444|webm-vp9-alpha|png-seq|gif|raw`. All but mp4 and raw keep alpha (what the scene doesn't paint is transparent); each writes its own extension, and `png-seq`'s `-o` is a pattern (`out-%05d.png`). `raw` is BGRA bytes. `gve frame --transparent` gives a transparent PNG.
  - It ends with what it wrote, `wrote out.mp4 (1920×1080): 300 frames, 10.00s`, and one line of per-frame timings: `frames=… total=…s (… fps) gpu=… | per frame ms: js=… layout+paint=… gpu+readback=… convert=… pipe_write=…`. `gpu` is the adapter and backend (`llvmpipe` means software). `js` and `layout+paint` are what your scene costs: aim for ≤ 3 ms together at 1080p.
  - `--json` also gives the frame size, gve's peak memory (`peak_rss_mb`, not ffmpeg's), what SVGs cost inside `layout_paint` (`svg_parse`, `svg_rasterize`, `svg_convert`, `svg_upload`) and how often their caches hit (`svg`: `lookups` vs `parses`, `raster_lookups` vs `rasters`), and how SVGs drew (`svg_route`; `svg.gpu_draws` SVGs as GPU paths, with `svg_build` and `svg_paint`). SVG markup that changes every frame is parsed and rasterized every frame; static markup moved by `style` transforms is drawn once.
- `gve studio <scene> [--at T]` opens a live-reloading preview window, paused at `T` seconds (default 0): for a person to watch the video while you edit it. Saving a file the scene uses (code, text, images, `fonts/`, media) reloads it; other files in the project, like a log or a rendered video, don't. It draws the rest of the video ahead, so it plays and scrubs without waiting.
  - Keys: Space play/pause, ←/→ step a frame, Home/End jump, L loop, N notes panel, B (held) the frame before the last reload, Esc clear the section.
  - Notes: paused, a click on the video opens a note there (a click while playing pauses). Enter adds it to `<scene>.notes.json` with the element under the click, Esc cancels. They show as pins on their frame (a section note's on every frame of it), in the notes panel and on the timeline (a tick, or a bar for a section). Answered ones can be accepted (removed) or reopened.
  - Timeline: the ruler scrubs and a click on the clips seeks. A drag across the clips selects a section: a note written on a frame of it is on that section (`t` to `until`), and L loops just it.
  - To quit: Ctrl+Q (Cmd+Q on macOS), close the window, or Ctrl+C in the terminal. The command runs until then, so start it in the background if you have more to do.
  - The terminal gets style and asset warnings and `console.log`, but a scene that fails to load, or doesn't exist, shows its error only in the window (over the last good frame, if there is one). Run `check` to read errors.
  - It needs a display. On a machine without one it keeps running with no window and no message: use `sheet` and `frame` there.

```
$ gve check scene.tsx
warning[overflow] t=0.00s scene.tsx:4:5 #card > text[0] "Revenue grew forty percent across every region this year"
  text sticks out 80px past the bottom of #card, which has a set size
  fix: give it more room or make it smaller; let text wrap (no whitespace-nowrap; min-w-0 on flex items), and don't fix the height of boxes that hold text
scene.tsx: 0 errors, 1 warning in 5 frames (0.00–1.97s)

$ gve inspect scene.tsx --t 1
t=1.00s on 640×360: x,y w×h in video px, after transforms
div[0] 0,0 640×360 scene.tsx:3:3
  #card 200,140 240×80 scene.tsx:4:5
    text[0] 216,156 208×128 [overflow] "Revenue grew forty percent across every region t…" scene.tsx:4:5
```

## Elements and the style prop

| Element | Notes |
|---|---|
| `div` and block tags (`p`, `h1`…`h6`, `section`, `main`, `header`, `footer`, `article`, `aside`, `nav`, `ul`, `ol`, `li`, `button`, `figure`, `blockquote`, `pre`, `table`, `tr`, `td`, `hr`, …) | Rendered as `div`. |
| `span`, `a`, `b`/`strong`, `i`/`em`, `code` | Inline runs inside a text block (`b` is bold, `i` italic, `code` mono): color, weight, italic, decoration, background, family. |
| `img src` | PNG, JPG, WebP, GIF, SVG. With one size set (`w-*` or `h-*`) the other follows the aspect ratio; with both, the image stretches to fill the box (`object-fill`, CSS's default): `object-contain` or `object-cover` keep its aspect. Also `object-none`, `object-scale-down`. Position the content (also `video`) with `object-center`, `object-top`, `object-top-left`, …, `object-bottom-right` or `object-[30%_20%]` (percentages or px). |
| `svg` (inline) | Any SVG markup (`path`, `linearGradient`, `pattern`, `text`, filters, …), rasterized as one image. On a hardware GPU, plain fills, strokes, gradients and single-shape clips draw as GPU paths instead, and only the rest of the SVG (text, filters, masks, faded groups) is rasterized, so its antialiased edges can differ slightly between machines; `GVE_SVG_GPU=1` or `GVE_SVG_GPU=0` forces either route (`gve render --json` reports it as `svg_route`). Size it with `class`, or with `width` and `height` attributes (px or `%`), which count on an axis no class or style sets and which it doesn't shrink below; without any of these it fills its container's width. The drawing fits inside the box at its aspect ratio, unless `preserveAspectRatio` stretches it (`none`), crops it (`xMidYMid slice`) or aligns it (`xMinYMin`, …); `object-*` is ignored; `currentColor` is the text color; colors in attributes and `style` (not in a `<style>` block) can also be anything `style` takes elsewhere (`oklch()`, `sky-400`), and `check` warns about one it can't read; attributes in React camelCase (`strokeWidth`) or as written (`viewBox`). |
| `video src` | `trimStart`, `playbackRate`, `volume`, `muted`. Sized like `img`, but with both sizes set it letterboxes (`object-contain`) unless given another `object-*`. |
| `audio src` | `trimStart`, `playbackRate`, `volume`. Not drawn. |

Every element takes `class` (or `className`), `style`, `id`, `key`. Other tags (`canvas`, `input`, …) throw. The default export also receives `{ t, frame, fps, width, height }` as props; `useVideo()` returns `meta`'s size, fps and duration.

Fragments work, `<>…</>` and `<Fragment key={…}>`, inside an inline `<svg>` too. The exception is directly inside `<Series>` or `<TransitionSeries>`, which throw on anything but their own sequences and transitions (an array from `map` is fine).

`style` overrides classes. Numbers are px, degrees for rotations; `opacity`, `scale*` and `fontWeight` are unitless, `lineHeight` a multiple of the font size, `originX`/`originY` fractions of the box. Keys:
- Transform: `x`, `y` (translate; `"50%"` is of the element's own size), `translateZ`, `rotate`, `rotateX`, `rotateY`, `rotateZ`, `scale`, `scaleX`, `scaleY`, `originX`, `originY`, `perspective` (px or `"none"`), `perspectiveOrigin` (`"50% 0%"`, `"top left"`), `backfaceVisibility` (`"hidden"`). `x` and `y` in px move by fractions of a pixel, so slow drifts are smooth: animate them, not `left` and `top`, which land on whole pixels, as percentages do. As they turn, a faint line can show between boxes that touch: give them a parent with a background.
- Media: `objectPosition` (`"30% 20%"`, `"0px 40px"`, `"top left"`), to pan inside an `img` or `video`.
- Box: `width`, `height`, `left`, `top`, `right`, `bottom`, `padding`, `paddingTop`/`Right`/`Bottom`/`Left`/`X`/`Y`, the same for `margin`, `gap`, `columnGap`, `rowGap`, `borderWidth`, `borderRadius` (1–4 lengths, like CSS), `borderTopLeftRadius` and the other three corners.
- Paint: `opacity`, `backgroundColor`, `color`, `borderColor`, `boxShadow`, `textShadow` (CSS syntax), `blur`, `backdropBlur` (the CSS `blur()` length), `brightness`, `contrast`, `grayscale`, `saturate` (CSS filter amounts: `0.75` or `"75%"`), `mixBlendMode` (`"screen"`, `"multiply"`, `"normal"`), `zIndex` (paint order among siblings).
- Text: `fontSize`, `fontWeight`, `letterSpacing`, `lineHeight`.

## Styling: the Tailwind v4 subset

1rem = 16px; the spacing unit is 4px. Arbitrary values (`w-[740px]`, `bg-[#0b0b0d]`, `text-[200px]`) and opacity modifiers (`bg-black/50`) work everywhere a value goes, except whole-number counts (`col-span-2`, `line-clamp-3`, not `col-span-[2]`); underscores are spaces. Unsupported classes warn with what to use instead.

- **Layout**: `flex`, `inline-flex`, `grid`, `inline-grid`, `block`, `hidden`, `invisible`; `flex-row|col(-reverse)`, `flex-wrap`, `flex-1|auto|initial|none`, `grow`, `shrink`, `basis-*`; `items-*`, `self-*`, `justify-*`, `content-*`; `gap-*`, `gap-x-*`, `gap-y-*`; `grid-cols-N`, `grid-rows-N`, track lists of px, %, `fr` and `auto` (`grid-cols-[320px_1fr]`, `grid-rows-[auto_1fr]`; not `repeat()` or `minmax()`), `col-span-N|full`, `row-span-N|full`; `relative`, `absolute` with `inset-*`, `inset-x/y-*`, `top/right/bottom/left/start/end-*`; `overflow-hidden|clip|visible` (also `-x-`/`-y-`); `z-*` (`z-10`, `-z-10`, `z-[5]`; see **Paint order** below).
- **`overlap-ok`**: draws nothing; `check` then accepts text in the element (and everything inside it) overlapping any other text. Every other warning still applies. On a component that takes `class`, pass it there.
- **Centring an absolute child**: `<div class="absolute left-1/2 top-1/2" style={{ x: "-50%", y: "-50%" }}>` (percentages in `x`/`y` are of the element's own size), or the classes `-translate-x-1/2 -translate-y-1/2`. `style`'s `x` replaces `translate-x-*` rather than adding to it, so to move a centred element, animate a child of it. As in CSS, `left-1/2` leaves it half the parent's width, where longer text wraps: use `absolute inset-x-0 flex justify-center`, or `whitespace-nowrap`.
- **Size and spacing**: `w-*`, `h-*`, `size-*`, `min-w/h-*`, `max-w/h-*` (spacing numbers, fractions `w-1/2`, `full`, `screen`, `px`, container sizes `max-w-3xl`), `aspect-square|video|4/3`; `p*-*`, `m*-*` (negative margins too, logical `ps`/`pe`/`ms`/`me`).
- **Borders and radius**: `border`, `border-2`, `border-x/y/t/r/b/l-*`, `border-dashed`; a border needs a color class (`border-sky-400`, one color for all sides); `rounded-*` (`xs`…`4xl`, `full`, `[12px]`) per side or corner (`rounded-t-*`, `rounded-tl-*`) and logical (`rounded-s-*`, `rounded-ee-*`).
- **Color and gradients**: `bg-*`, `text-*`, `border-*` with the Tailwind palette, hex, `rgb()`, `hsl()`, `oklch()`. Linear: `bg-linear-to-r` (any side or corner) or an angle (`bg-linear-45`, `-bg-linear-45`, `bg-linear-[135deg]`) with `from-*`, `via-*`, `to-*` and positions (`from-10%`, `via-30%`); or listed stops, 2 to 4 (`bg-linear-[90deg,#f00,#0f0_30%,#00f]`, `bg-[linear-gradient(to_right,…)]`). Radial: `bg-radial` or `bg-radial-[at_25%_25%]` with the same stops (a glow: `bg-radial from-sky-400/60 to-transparent`), or `bg-[radial-gradient(…)]`. `/srgb` or `/oklab` picks the interpolation (`bg-linear-to-r/srgb`); v3's `bg-gradient-to-*` works too.
- **Text and fonts**: `text-xs`…`text-9xl` (with `/N` line height: `text-4xl/10`), `text-left|center|right`, `font-thin`…`font-black`, `font-[650]`, `font-sans|serif|mono`, `font-[Inter]` (Inter is bundled; else a family in `fonts/`; quote names that look like weights: `font-['Black']`), `leading-*`, `tracking-*`, `italic`, `underline`, `line-through`, `uppercase`, `lowercase`, `capitalize`, `tabular-nums`, `proportional-nums`, `font-features-['ss01','cv11']`, `[font-feature-settings:'cv11'_0]`, `whitespace-nowrap`, `whitespace-pre-line` (keep the line breaks in text like `{"Build faster\nShip sooner"}`), `whitespace-pre-wrap` (keep line breaks and spaces), `text-balance` (rows of even length, for text of 2 to 6 rows), `truncate`, `text-ellipsis`, `line-clamp-N`.
- **Line height** is 1.5 times the font size unless you set it, not the font's own as in CSS: a line of `text-[100px]` or `style={{ fontSize: 100 }}` is 150 px tall. The named sizes bring Tailwind's (`text-4xl` 40px, `text-5xl` and up exactly the font size). `leading-*` beats both.
- **Shadows and effects**: `shadow-2xs`…`shadow-2xl`, `shadow-<color>`, `shadow-xl/20`, `shadow-[0_8px_24px_#0008]`; `text-shadow-2xs`…`text-shadow-lg`, `text-shadow-<color>`, `/opacity`; `opacity-*`; `blur-*` and `backdrop-blur-*` (`xs` 4px … `3xl` 64px, `[10px]`); color filters `brightness-*`, `contrast-*`, `saturate-*` (percent: `brightness-75`, `saturate-150`, `contrast-[1.25]`) and `grayscale` (`grayscale-50`), e.g. to match or dim footage: `<video class="size-full object-cover brightness-75 saturate-50" />`; blend modes `mix-blend-screen` (lightens: highlights, light leaks) and `mix-blend-multiply` (darkens: shadows, tints), `mix-blend-normal` being the default (see **Blend modes** below).
- **Transforms**: `translate-*`, `rotate-*`, `scale-*`, `scale-x/y-*` (negative too), `origin-*` (`top-left`, `[25%_75%]`), and 3D below.

Limits:
- Gradients have at most 4 stops; radial ones are CSS's default ellipse (no `circle` or sizes); no conic gradients or background images (use an absolute `<img>` with `object-cover`).
- No gradient text: `bg-clip-text` warns and the gradient fills the box. Use a solid color, or `<text>` in an inline `<svg>`:

  ```tsx
  <svg viewBox="0 0 900 160" class="w-[900px]">
    <defs>
      <linearGradient id="g"><stop offset="0" stopColor="#38bdf8" /><stop offset="1" stopColor="#d946ef" /></linearGradient>
    </defs>
    <text x="450" y="120" textAnchor="middle" fontFamily="IBM Plex Sans" fontSize="120" fontWeight="700" fill="url(#g)">Gradient text</text>
  </svg>
  ```
- **Glows:** a radial gradient reaches its last stop at the box's corners, so `bg-radial from-sky-400 to-transparent` still shows the box's edges (as in CSS). End it early for a soft glow: `bg-radial from-sky-400 to-transparent to-70%`.
- `overflow-hidden` clips children to the element's rounded box, inside its border, as in CSS (per-corner radii too; its own shadow isn't clipped). On an element that turns, it ignores the rounding, and clips to the bounding box (`rotated-clip`): one that sets `rotate*` or `translateZ`, or is in one that does, even while it's 0, so an animation's corners don't change at its end. So does a mirrored one. `overflow-x-hidden` or `overflow-y-hidden` alone doesn't round. It's close to free where fills and images end at the corners; text, SVGs, zoomed images and thin gradient bars that reach past a corner cost a small layer each.
- No filters besides blur, brightness, contrast, grayscale and saturate (no `hue-rotate`, `invert`, `sepia`, `drop-shadow`, or backdrop filters besides `backdrop-blur`), no blend modes besides screen and multiply (no `bg-blend-*`), masks, `space-*`, `divide-*`, `ring`, `outline`, `skew`, `fixed`/`sticky`, floats, columns, `text-justify`, CSS variables, variants or `animate-*`.
- **Paint order**: siblings paint in document order, later ones on top. `z-*` or `zIndex` (whole numbers, 0 by default, no `position` needed) paints siblings from the lowest to the highest instead, equal ones in document order; layout doesn't change. Unlike CSS, it never reaches past the parent: a `z-50` child stays under whatever covers its parent, and a `-z-10` child stays above its parent's background. `<TransitionSeries.Sequence>` scenes always stack in order, the later one on top: `z-*` on them has no effect.
- `opacity` fades an element and its children as one, like CSS: what's covered inside stays covered. So while it's below 1, a `backdrop-blur` or blend mode on a child sees only what's inside the faded element; on the faded element itself, it still sees what's behind.
- A blurred or color-filtered element is clipped after it's filtered. A rotated `backdrop-blur` box blurs what's under its bounding box.
- **Blend modes** work like CSS `mix-blend-mode`: the element and its children are composited as one group first (they overlap normally inside it), then the group's premultiplied result is blended once with what's painted behind it. Where the group is transparent the backdrop is unchanged, and its opacity mixes the blended result with the backdrop. An ancestor with an opacity below 1, a blur, a color filter or a blend mode keeps the blend inside it. Unlike CSS, an ancestor's transform doesn't: it still blends with what's behind that ancestor.
- Use ` ` (non-breaking space) to keep runs of spaces. In a flex row, give `flex-1` items `min-w-0` so long text wraps instead of widening them.

A highlight sweeping over a card: a screen-blended gradient lightens what it passes over and never darkens it, where a normal one would paint over it.

```tsx
function Shine({ children }) {
  const t = useTime()
  const x = interpolate(t, [0.5, 1.5], [-100, 100], { extrapolateLeft: "clamp", extrapolateRight: "clamp" })
  return (
    <div class="relative overflow-hidden rounded-2xl">
      {children}
      <div class="absolute inset-0 bg-linear-to-r from-transparent via-sky-400 to-transparent mix-blend-screen" style={{ x: `${x}%` }} />
    </div>
  )
}
```

## 3D

Like CSS: the **parent** sets the viewer with `perspective-*` (`dramatic` 100px, `near` 300px, `normal` 500px, `midrange` 800px, `distant` 1200px, `[900px]`, `none`) and `perspective-origin-*`; a child turns with `rotate-x-*`/`rotate-y-*` (degrees, negative too, `rotate-y-[0.25turn]`) and moves with `translate-z-*`. Without a parent's perspective a turn only narrows the element. Positive `rotate-y` turns the right side away; positive `rotate-x` tips the top away. `rotate-x`, `rotate-y` and `rotate-z` apply in that order after `translate`, `rotate` and `scale`, about `origin-*` (so `rotate-z-*` isn't `rotate-*`: after `scale-x-200` it shears).

```tsx
<div class="perspective-[1000px]">
  <div class="relative size-64 transform-3d" style={{ rotateY: 180 * p }}>
    <div class="absolute inset-0 backface-hidden bg-white">Front</div>
    <div class="absolute inset-0 backface-hidden rotate-y-180 bg-indigo-600">Back</div>
  </div>
</div>
```

- `transform-3d` keeps children in the element's 3D space (cards with two faces, cubes); without it (`transform-flat`, the default) they're drawn flat on its plane.
- `backface-hidden` hides an element while its back faces the viewer.
- **No depth sorting**: later siblings paint on top. Hide back faces or order the faces yourself (`zIndex` can change every frame).
- `opacity` on a `transform-3d` element keeps its children in 3D (CSS would flatten them), so a whole cube can fade, as one.
- What's behind the viewer (tipped through the camera, or `translate-z` past the perspective distance) isn't drawn.

**A cube**: each side is a wrapper that turns, around a face that moves out by half the cube's size (`size-80` is 320px, `translate-z-40` 160px). Both on one element would move first and turn in place, so the sides would cross in the middle. `backface-hidden` hides the far sides, so their order doesn't matter.

```tsx
const sides = [
  { name: "Front", rotateX: 0, rotateY: 0, color: "bg-sky-700" },
  { name: "Right", rotateX: 0, rotateY: 90, color: "bg-indigo-700" },
  { name: "Back", rotateX: 0, rotateY: 180, color: "bg-rose-700" },
  { name: "Left", rotateX: 0, rotateY: -90, color: "bg-emerald-700" },
  { name: "Top", rotateX: 90, rotateY: 0, color: "bg-amber-700" },
  { name: "Bottom", rotateX: -90, rotateY: 0, color: "bg-slate-700" },
]

function Cube() {
  const t = useTime()
  return (
    <div class="perspective-[1200px]">
      <div class="relative size-80 transform-3d" style={{ rotateX: -20, rotateY: t * 45 }}>
        {sides.map(({ name, rotateX, rotateY, color }) => (
          <div class="absolute inset-0 transform-3d" style={{ rotateX, rotateY }}>
            <div class={`size-full flex items-center justify-center translate-z-40 backface-hidden text-5xl text-white ${color}`}>{name}</div>
          </div>
        ))}
      </div>
    </div>
  )
}
```

**A fan of cards** is flat: every card turns about one point below it. An origin may lie outside the box: `originY: 1.5` (or `origin-[50%_150%]`) is half a card's height under its bottom edge.

```tsx
const cards = ["Plan", "Draw", "Build", "Test", "Ship"]

function Fan() {
  const t = useTime()
  return (
    <div class="relative w-60 h-80 overlap-ok">
      {cards.map((name, i) => {
        const open = spring({ t, delay: stagger(i, 0.06, 0.3), config: { damping: 14 } })
        return (
          <div
            class="absolute inset-0 p-5 rounded-2xl bg-white border-2 border-slate-300 text-3xl font-bold text-slate-900"
            style={{ originY: 1.5, rotate: (i - 2) * 14 * open }}
          >
            {name}
          </div>
        )
      })}
    </div>
  )
}
```

## Time and transitions

Signatures in `gve.d.ts`. Inside any sequence, `useTime()` restarts at 0. A `<Sequence>`'s children may be a function `(t) => …`; `name` labels it on the sheet and in Studio. `<AbsoluteFill>` is `absolute inset-0 flex flex-col` plus your classes.

**`meta.duration` is yours to add up**; nothing derives it from the sequences. A `<Series>` lasts the sum of its sequences (plus offsets), a `<TransitionSeries>` the sum of its sequences minus its transitions: 3 s + 4 s with a 0.5 s transition is `duration: 6.5`. Too short cuts the ending off, too long ends on whatever is outside the sequences (often an empty background). `check` reports neither; it only catches a sequence that starts after the end (`sequence`) and audio still playing there (`audio-cut`). The last tile of `gve sheet` shows how it ends.

Presentations match Remotion: `fade()` only fades the entering scene in (a crossfade only when scenes paint their own opaque background); `slide()` pushes the exiting scene out (`mode: "cover"` slides over it); `wipe` is a straight edge; `zoom` moves through the cut; `flip` turns the scene over like a card; `cube` turns the scenes like a cube's sides. Write your own as `(progress, phase) => ({ style })`. **Over a shared background** (transparent scenes on one `<Background>`), `fade()` and `slide({ mode: "cover" })` show both scenes, then cut: use `fade({ shouldFadeOutExitingScene: true })` or push mode.

## Animation helpers

All pure, from `"gve"`, documented in `gve.d.ts`: `interpolate` (extrapolation `extend` by default, `clamp`, `identity`, `wrap`), `interpolateColors`, `spring` (closed form, Remotion's config), `Easing` (`linear`, `ease`, `quad`, `cubic`, `quart`, `quint`, `sine`, `expo`, `circ`, `back(s)`, `elastic(b)`, `bounce`, `bezier(…)`, wrapped by `in`/`out`/`inOut`), `stagger`, `random`, `noise2D`, `noise3D`, `splitWords`, `splitChars`, `typewriter`, `parseCSV`.

## Motion blur

Fast motion strobes without it (a rolling `<Counter>`, a slide push, a whip pan). Turn it on per scene with `meta.motionBlur: { samples: 8, shutter: 180 }`, or per render with `--motion-blur [S]` (default 8 samples) and `--shutter DEG` (default 180, at most 360); the flags override `meta`, and `--motion-blur 1` turns it off. Each frame averages, in linear light, `samples` renders spread over a shutter that opens at the frame's time for `shutter / 360` of a frame.

- What shows (sequences, loops, transitions), `useFrame()` and `Math.random()` follow the frame, so cuts stay hard. Motion driven by `useFrame()` doesn't blur; animate with `useTime()`.
- A moving frame costs about `samples` frames; frames where nothing moves render once.
- `sheet`, `check`, `inspect` and Studio show sharp frames; look at a blurred one with `gve frame --t T --motion-blur`.
- 8 samples suit most motion, 16 very fast spins.

## Captions

`<Captions words={words} look="karaoke" />`: `words` is `{ text, start, end }[]` in seconds relative to the enclosing sequence (a transcriber's word timestamps, or `cuesToWords(parseSRT(srt))`). Pages split at `maxChars` (default 32), `maxWords` and pauses over `maxGap` (default 0.6 s). There are as few pages as those allow, broken after punctuation and into even lengths where possible. `paginate` gives the pages themselves. Defaults: `text-7xl` bold white, centered at `bottom-[12%]`; override with `class` (`bottom-[20%] text-5xl gap-x-3`) and `highlightClass`. Keep `words` a module-level constant (pages are cached per array).

`cuesToWords` estimates: it shares each cue's time among its words by their number of characters, so a highlight can run ahead of or behind the voice inside a cue (never past its ends). Short cues keep it close; a transcriber's word timestamps are exact.

**In 9:16** (1080 px wide) a line holds about 24 characters at `text-7xl`, 18 at `text-8xl` and 13 at `text-9xl`. The default `maxChars` of 32 gives two or three lines; `maxChars={18}` keeps `text-7xl` to one.

**Over images, video and gradients** `check` can't test the contrast. Put a scrim between the footage and `<Captions>`: `<div class="absolute inset-x-0 bottom-0 h-1/2 bg-linear-to-t from-black/90 via-black/60 to-transparent" />`.

**Following SRT cues exactly**: pages ignore cue boundaries. Words of two cues share a page when they fit in `maxChars` and the pause between them is at most `maxGap`, and the page stays up through that pause. To show each cue from its start to its end, give it its own sequence. A long cue still gets several pages:

```tsx
import { Captions, cuesToWords, parseSRT, Sequence } from "gve"
import srt from "./subs.srt"

export const meta = { width: 1080, height: 1920, fps: 30, duration: 10 }

const cues = parseSRT(srt).map(({ start, end, text }) => ({
  start,
  length: end - start,
  words: cuesToWords([{ start: 0, end: end - start, text }]),
}))

export default function Video() {
  return (
    <div class="size-full bg-slate-950">
      {cues.map(({ start, length, words }) => (
        <Sequence name="Cue" from={start} duration={length}>
          <Captions words={words} maxChars={24} />
        </Sequence>
      ))}
    </div>
  )
}
```

**Word timings for generated speech**: use the timestamps your text-to-speech service returns, or run a transcriber on the clip. `whisper intro.wav --word_timestamps True --output_format json` writes `intro.json`:

```tsx
import intro from "./intro.json"

const words = intro.segments.flatMap((s) => s.words.map(({ word, start, end }) => ({ text: word, start, end })))
```

A transcriber can mishear: compare the words with your script and correct them in the JSON.

**Narration**: make one voiceover clip per scene, not one for the whole video. `gve probe intro.wav` gives a clip's length, which is that scene's `duration`, so the cuts land exactly between clips and each clip's captions start at 0:

```tsx
import intro from "./intro.srt"
import demo from "./demo.srt"

export const meta = { width: 1280, height: 720, fps: 30, duration: 5.5 } // 2.4 + 3.1

const scenes = [
  { name: "Intro", clip: "intro.wav", length: 2.4, words: cuesToWords(parseSRT(intro)) },
  { name: "Demo", clip: "demo.wav", length: 3.1, words: cuesToWords(parseSRT(demo)) },
]

export default function Video() {
  return (
    <div class="size-full bg-slate-950">
      <Series>
        {scenes.map(({ name, clip, length, words }) => (
          <Series.Sequence name={name} duration={length}>
            <audio src={clip} />
            <Captions words={words} />
          </Series.Sequence>
        ))}
      </Series>
    </div>
  )
}
```

In a `<TransitionSeries>`, add the length of the transition after it to each scene's `duration`, or the next clip starts before this one ends.

**Music under the narration**: put it outside the sequences, so its `t` is the video's. This one drops while a clip speaks, comes back in the pauses and fades out at the end:

```tsx
const speech = [[1, 4.6], [6, 10.2]] // start and end of each voice clip, in the video's time
const clamp = { extrapolateLeft: "clamp", extrapolateRight: "clamp" } as const

function Music() {
  const t = useTime()
  const { duration } = useVideo()
  const voice = Math.max(...speech.map(([from, to]) => interpolate(t, [from - 0.3, from, to, to + 0.5], [0, 1, 1, 0], clamp)))
  const end = interpolate(t, [duration - 1.5, duration], [1, 0], clamp)
  return <audio src="music.mp3" volume={(0.6 - 0.45 * voice) * end} />
}
```

Music shorter than the video goes in a `<Loop>` of its length; compute the volume outside the loop, where `t` doesn't restart.

## Media

- A `<video>` shows `trimStart + t * playbackRate` of its file, where `t` is the enclosing sequence's time. `gve probe` gives a file's real length.
- `playbackRate` is constant per clip: for a speed change, cut into two sequences with matching `trimStart`.
- `volume` is read every frame, so any function of `t` works: fades, ducking music under a voiceover (recipe in **Captions**).
- `gve render` mixes all audio into one track in the file: 48 kHz stereo, AAC at 192 kb/s in mp4, PCM in mov, Opus in webm; gif, png-seq and raw have none. Volumes add up; a mix over full scale is soft-clipped, with a warning that says by how much.
- `gve probe scene.tsx` measures that mix without drawing the video, and `gve probe out.mp4` any file's audio: integrated loudness (LUFS), true peak (dBTP) and every silence of 2 s or more (below -60 dBFS). `--json` has them under `audio`: `loudness_lufs`, `true_peak_dbtp` (`null` where there's nothing to measure), `silent: [{ start, end }]` and, for a scene, `over_full_scale_db` (0 if the mix fits).
- Give two copies of the same file in one sequence different `key`s.
- Images and video frames are cheap to draw.

## The kit: `gve/kit`

Props and defaults for every component are in `gve.d.ts`. Each reads time from its enclosing sequence; `TitleCard`, `LogoReveal` and `Background` fill the frame. `LowerThird` wipes in when its sequence starts and out when it ends. `KineticText` wraps like text (align with `justify-start`). `BarChart` fills its parent's width (set its height with `class`); `LineChart` takes plot `width`/`height` in px, and either `data` (one line; `color`, `area`, `callout`) or `series` (several):

```tsx
<LineChart
  light
  series={[
    { name: "Bus", color: "#b45309", data: [{ label: "2024", value: 25 }, { label: "2025", value: 27.8 }] },
    { name: "Bike", color: "#047857", data: [{ label: "2024", value: 26 }, { label: "2025", value: 28.1 }] },
  ]}
  format={{ suffix: "%" }}
/>
```

The series share one axis, with a legend above it and each line's last value at the right, inside `width`, moved apart where lines end close together. Points with the same `label` share a column, so a series may start late or end early. When no series has every label, pass them all in order: `labels={["2022", "2023", "2024"]}`. `light` gives both charts dark text, gridlines and tags for a light background; pick darker line and bar colors yourself (`text-*` in `class` changes only the main text).

`Counter` keeps the final value's width and decimals, so nothing around it moves; `mode="roll"` is an odometer. `Callout` coordinates are px in the positioned parent. Helpers: `formatNumber`, `formatAs`, `axisLabels`, `ticks`, `scaleLinear`, `tokenize`.

**Timing**, in seconds from the sequence's start plus `delay` (which all but `LowerThird` and `Background` take):

| Component | By default |
|---|---|
| `TitleCard` | Lines start 0.15 apart and rise for 0.8. |
| `LowerThird` | Wipes in for 0.6 and out for the sequence's last 0.6. |
| `KineticText` | A word every 0.08 or a letter every 0.03 (`stagger`), 0.6 each. |
| `LogoReveal`, `Callout` | Done after 1.35 and 0.9. |
| `Counter`, `LineChart` | `duration` 1.5 and 2. |
| `BarChart` | `duration` 0.9 for each bar, 0.12 apart (`stagger`). |
| `CodeBlock` | All there; `typewriter` types 30 characters a second, `typewriter={50}` 50. |
| `ProgressBar` | Fills over the whole video's length: in a sequence, pass that sequence's `duration`. A `value` from 0 to 1 sets it by hand. |

For a chart the kit doesn't have, three of the helpers make the axes. `ticks(min, max, count = 5)` gives about `count` round values that cover the range, so its first and last are the axis' ends. `scaleLinear(domain, range)` returns a function from values to px (it doesn't clamp). `axisLabels(ticks, format)` prints the ticks with one unit and enough decimals to tell them apart.

```tsx
const data = [{ x: 1, y: 420 }, { x: 2.5, y: 910 }, { x: 4, y: 1340 }, { x: 6, y: 2280 }]
const [width, height] = [900, 480]
const values = ticks(0, Math.max(...data.map((d) => d.y))) // [0, 500, 1000, 1500, 2000, 2500]
const labels = axisLabels(values, { compact: true, prefix: "$" }) // ["$0.0K", "$0.5K", … "$2.5K"]
const x = scaleLinear([0, 6], [0, width])
const y = scaleLinear([0, values[values.length - 1]], [height, 0]) // flipped: px count from the top

function Scatter() {
  const p = interpolate(useTime(), [0, 1], [0, 1], { easing: Easing.out(Easing.cubic), extrapolateRight: "clamp" })
  return (
    <div class="relative text-2xl text-white/70 tabular-nums" style={{ width, height }}>
      {values.map((value, i) => (
        <div class="absolute inset-x-0 h-px bg-white/15" style={{ top: y(value) }}>
          <div class="absolute right-full mr-4 -top-4 whitespace-nowrap">{labels[i]}</div>
        </div>
      ))}
      {data.map((d) => (
        <div class="absolute size-6 -ml-3 -mt-3 rounded-full bg-sky-400" style={{ left: x(d.x), top: y(d.y), scale: p }} />
      ))}
    </div>
  )
}
```

## Equations: `gve/math`

```tsx
import { Morph, tex, Write } from "gve/math"

const at = { x: 960, y: 560, size: 120 } // the middle of the equation, and its baseline
const square = tex("(a+b)^2", at), expanded = tex("a^2 + 2ab + b^2", at)
const colors = { a: "#58c4dd", b: "#83c167" }

<svg viewBox="0 0 1920 1080" class="absolute inset-0">
  {t < 3
    ? <Write glyphs={square} delay={0.5} colors={colors} />
    : <Morph from={square} to={expanded} delay={3} colors={colors} />}
</svg>
```

- `tex` takes display-math LaTeX with `amsmath`, `\boldsymbol`, `\cancel` and `\newcommand` (for that one call). Not `\color` (use `colors`) or `\tag`. Write it with `String.raw`, or double every backslash. It returns glyphs in the coordinates of the `<svg>` they're drawn in, and throws on LaTeX it can't read. Dashed table lines draw solid.
- `<Write>` stays once written, and `<Morph>` shows `from` until its `delay` and `to` when it's done. So show one of them at a time, and give each step of a derivation the `from` it had as `to`: the `math` template does that from a list.
- **Parts** have names: the character they show (`x`, `2`, `=`; a minus is `−`, U+2212), `line` for fraction bars, roofs of roots and frames, or a name you give, `\class{lhs}{2x+1}`. `colors` and `<Morph pairs>` go by them.
- `<Morph>` pairs parts of the same name by itself: in reading order if both sides have as many, otherwise the nearest. `pairs={[["y", "f"]]}` sends one name to another. Parts left over fade out, new ones are written.
- For anything else, a glyph is `{ part, contours, x, y }`: draw it yourself with `<path d={glyphPath(glyph)} />`.
- Letters come from the maths font: Latin without accents (`\acute{e}` for é), Greek by command (`\alpha`) and symbols. Draw other text beside the equation.
- Give graphs and whatever else holds still an `<svg>` of their own, so the moving equation doesn't redraw them.

## Templates

`gve new [dir] --template NAME` (no `dir`: the current folder, if empty); each renders as is and checks clean, and has a `README.md`.

| Template | Format | What's in it |
|---|---|---|
| `blank` | 16:9, 4 s | A title and subtitle that rise in over a dark gradient. |
| `explainer` | 16:9, 19 s | Title → three points with icons → bar chart → outro; karaoke captions from `words.json`. |
| `vertical-short` | 9:16, 13 s | Popping hook, three quick beats, CTA, boxed captions, progress bar; safe margins for platform UI. |
| `product-launch` | 16:9, 16 s | Logo reveal → feature slides (callout, chart, code) → CTA. |
| `data-story` | 16:9, 16 s | Charts and totals computed from `data.csv`, a callout on the peak. |
| `math` | 16:9, 16 s | A graph and its algebra: why the slope of x² is 2x. Equations are a list of LaTeX steps, each growing out of the last. |

## npm packages

DOM-free packages work: `d3-scale`, `d3-shape`, `d3-array`, `d3-interpolate`, `chroma-js`, `date-fns`, `lodash-es`, `simplex-noise`, … Run `npm install d3-shape` in the project folder (plus `npm install -D @types/d3-shape` if it ships no types), then `import { line } from "d3-shape"`. Node is only needed to install; rendering never runs it.

- Packages load from the project's `node_modules` (pnpm's layout works), resolved like a bundler: `exports`/`imports` with the `import`, `module` or `default` condition, else `module`, else `main`. Nothing outside the project folder loads, even through a symlink.
- ESM and CommonJS both work. A CommonJS package's `module.exports` is its default export, and names it visibly assigns are named exports. When a named import fails with `Could not find export` (lodash), import the default and read the name from it: `import _ from "lodash"; _.chunk`.
- Packages see the same seeded `Math.random` and frozen `Date`; `process.env.NODE_ENV` is `"production"`.
- A package that imports `fs`, `path`, `node:*`, … or touches `window`, `document`, `Buffer` or `process` (beyond `env.NODE_ENV`) fails, with an error naming the package. `d3-selection` and `d3-transition` need the DOM; `d3-scale` and `d3-shape` don't.
- Draw what a package computes with GVE elements, e.g. a d3 path as the `d` of a `<path>` in an inline `<svg>`: `<path d={area<number>().x(…).y0(520).y1(…)(data) ?? ""} fill="#38bdf8" />`.

## Performance

- Thousands of nodes per frame are slow. Draw repeating marks (dots, grids, noise) as **one** inline SVG with a `<pattern>` and move it with `style={{ x, y }}`.
- An inline SVG whose markup doesn't change is rasterized once and cached; one whose markup changes is rasterized every frame, all of it without a GPU; `check` doesn't time that. Put what holds still (a grid, axes, a finished line) in an `<svg>` of its own under or over the one that moves, and animate an SVG's position, opacity or a clipping wrapper rather than its attributes. A `<g opacity>` over a large area is slow too: fade the `<svg>` with `style={{ opacity }}`.
- Very large text blocks are costly; images and video frames are not.
- Blur costs a pass. `backdrop-blur-*` copies and blurs what's under the box (about 3.5 ms a frame at 1080p on the software GPU for a 600×300 `backdrop-blur-xl` card); `blur-*` and color filters draw the element offscreen first (about 15 ms for a full-screen `blur-xl`). Blur small regions, and drop the class (or `blur: 0`) when it isn't visible. Static text shadows are cheap; an animated shadow blur costs under 1 ms a frame for a 160 px title.

## Errors and warnings

- **Errors stop the frame** and point at your source: `TypeError: cannot read property 'map' of undefined at Video (scene.tsx:6:84)`, then the line with a caret. Fix the line it names.
- **Warnings don't stop anything.** Each names the element path (`div[0] > div[2]`, counting element children from the root, or `#id` when it has one: add `id`s to find things quickly) and the input: `warning: div[0] > div[2]: space-x-4: space-x isn't supported; use flex with gap-x-*`. Treat every warning as a bug, except an overlap you mean: mark that `overlap-ok`.
- A frame renders the same every time. If something looks wrong only sometimes, look for module-level state.

## Notes file

`scene.tsx`'s notes are in `scene.notes.json` next to it (no file means no notes):

```json
{ "notes": [
  { "id": "n1", "t": 3.2, "x": 812, "y": 140,
    "element": "#title", "text": "Revenue grew 40%",
    "note": "this comes in too late",
    "status": "done", "reply": "title now starts at 0.4s" }
] }
```

- `t` in seconds, `x`/`y` in video px. A section note also has `until`, its end in seconds (`"t": 3, "until": 5`): the note is about everything from `t` to `until`. `element` is the path `inspect` and `check` print (`#id` or `div[0] > text[1]`) and `text` that element's text when it has some; both are left out for a pin on empty space.
- `status` is `open` (the default when missing) or `done`; `check` lists only open notes. The agent sets `done` and a one-line `reply`; the user accepts a done note (it's removed) or reopens it (the reply stays).
- Keep fields you don't know when editing the file; newer versions add more.

## Coming from a web page

A CSS animation becomes an `interpolate` from its delay to its delay plus duration:

```tsx
// .badge { animation: rise 0.6s ease-out 0.2s both, pulse 2s ease-in-out -0.5s infinite alternate }
// @keyframes rise { from { opacity: 0; translate: 0 40px } }
// @keyframes pulse { to { scale: 1.1 } }
function Badge() {
  const t = useTime()
  const rise = interpolate(t, [0.2, 0.8], [0, 1], {
    easing: Easing.bezier(0, 0, 0.58, 1),
    extrapolateLeft: "clamp",
    extrapolateRight: "clamp",
  })
  const cycle = ((t + 0.5) / 2) % 2 // 0 to 2: there and back; the negative delay starts it 0.5 s in
  const pulse = Easing.bezier(0.42, 0, 0.58, 1)(cycle < 1 ? cycle : 2 - cycle)
  return <div class="p-4 bg-sky-700 text-4xl text-white" style={{ opacity: rise, y: (1 - rise) * 40, scale: 1 + 0.1 * pulse }}>New</div>
}
```

- **Fill**: `both` and `forwards` hold the last value, so clamp. With `forwards` alone the element has its own style until the delay is over: `t < 0.2 ? 1 : …`.
- **Repeats**: `infinite` without `alternate` is `(t / 2) % 1`.
- **Curves**: `ease` is `Easing.bezier(0.25, 0.1, 0.25, 1)`, `ease-in` `(0.42, 0, 1, 1)`, `ease-out` `(0, 0, 0.58, 1)`, `ease-in-out` `(0.42, 0, 0.58, 1)`. `Easing.ease` is CSS's `ease-in`, not its `ease`.
- **More keyframes** are more stops: 0%, 50% and 100% of 2 s are `interpolate(t, [0, 1, 2], [0, 300, 100], …)`. The easing applies between each two stops, as in CSS.
- **Fonts**: system fonts aren't used. Copy the files into `fonts/`; every face of a `.ttc` collection is used, so macOS fonts like `HelveticaNeue.ttc` work as they are.
- **Line height**: where the page sets none, browsers use the font's own (Georgia about 1.14) and GVE 1.5, which puts text lower. Add it: `leading-[1.14]`.
- **Boxes**: padding and borders count inside `w-*` and `h-*` (`box-sizing: border-box`). `h1`, `p`, `ul` and the rest have no margins, sizes or bullets of their own.

## Coming from Remotion

- **Seconds, not frames.** `useTime()` instead of `useCurrentFrame()`; `from`, `duration`, `delay`, `trimStart` and `spring({ t })` take seconds.
- `class` and Tailwind instead of CSS-in-JS; transforms are the `style` keys `x`, `y`, `scale`, `rotate`, `rotateX`… (not `transform`); `perspective` goes on the parent.
- `<Sequence>`, `<Series>`, `<Loop>`, `<TransitionSeries>`, `<AbsoluteFill>`, `interpolate`, `spring`, `Easing`, `fade`, `slide`, `wipe`, `flip` behave like Remotion's.
- `<video>`/`<audio>` instead of `<OffthreadVideo>`/`<Audio>`; volume is a value computed from `t`, not a callback.
- No `useState`, `useEffect`, `delayRender`, `staticFile` or `<Img>`: there's nothing to wait for, and paths are project-relative.
