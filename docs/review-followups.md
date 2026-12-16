# Review follow-ups (lead-tracked)

## From M0 review (all reproduced by the reviewer unless noted)
Fix after Neon's perf branch merges (it owns render.rs/main.rs right now):
- [ ] A failed worker leaves the other workers running (main.rs ~91-98). Kill and wait on all children on error.
- [ ] A failed render leaves a valid-looking partial MP4 and has already overwritten the old output (render.rs ~134). Write to a temp path, rename on success.
- [ ] `--range` isn't validated: reversed ranges, ranges past the end, u32 wrap in parallel splitting (main.rs ~43-66).
- [ ] An apostrophe in the output path breaks the concat list (main.rs ~75-80). Escape `'` per the ffmpeg concat syntax.
- [ ] `GPUI_FONTS_GAMMA` / `*_ENHANCED_CONTRAST` env vars change pixels. Clear them at startup.

For the bridge rewrite (B3):
- [ ] `Root::render` does `tree.take()`, so a second draw is blank. Keep the tree.
- [ ] Images don't settle: draw → `run_until_parked` → redraw until nothing is pending, before capture.
- [ ] Add fonts through `cx.update(|cx| cx.text_system().add_fonts(..))` (the window's text system), before the first draw.
- [ ] `render_frame` should take a `Node`; main/the caller connects JS → renderer.

For the bridge / GPUI patch:
- [ ] Gradient angles: `bg-linear-to-br` should follow CSS's box-dependent angle (≈150.6° on 1920×1080). GPUI's shader also scales the direction by aspect ratio, so `bg-linear-[135deg]` renders at ≈119° on 16:9. Resolve CSS angle → GPUI angle in the bridge once bounds are known, or fix it in the shader.

Covered by B1 (JS runtime):
- [x] Seeded Math.random, frozen Date (in B1's brief); fractional fps (sent to B1).

## Deferred from the GPUI transform review
- [ ] Rotated `overflow-hidden` clips to the rotated element's bounding box, not the rotated box (needs local-space clip masks). `gve check` should warn when overflow-hidden sits on a rotated element.
- [ ] Path gradients don't follow element transforms (evaluated in device space).
- [ ] Glyph atlas tiles are never evicted: a long zoom on large text grows the atlas for the window's lifetime.

## Renderer gaps found by the transitions/captions work
- [x] Text shadow (CSS `text-shadow` / Tailwind `text-shadow-*`): captions over bright footage need it. Done as a blurred glyph pass (`gpui: text shadow`), with `blur-*`/`backdrop-blur-*`.
- [x] Wire scale so `zoom`, `flip` and the `pop` caption look render fully (comes with the transform patch). `flip` is now a perspective flip.

## From the media review
- [ ] `playbackRate` is constant per clip (decision: changing it mid-clip would need integrating rate over time, which breaks "pure function of t"). Document it in the jsx-runtime doc comment for <video>/<audio>, and have `gve check` warn when a media key's rate changes between frames.

## Renderer gaps found by `gve check`
- [ ] `line-clamp-*` cuts the last line mid-word with no ellipsis: GPUI keeps the rest of the text on the clamped row and the box clips it. CSS ends the last row with "…". `check` reports it as `truncated`.

## For the integration fix round (assets.rs)
- [ ] Bundle IBM Plex Sans Light (300) and Medium (500) (+ italics if small); `font-medium` is common in Tailwind and currently renders as Regular silently. Warn once when a requested weight/style isn't available for the family and say which one is used.

## Queued: perspective transforms (decided; after the blur patch lands)
- [x] GPUI: projective (3×3) element transforms with perspective-correct sampling and local-space SDFs; nested 3D (`transform-3d`), `backface-hidden`.
- [x] Style: Tailwind v4 `rotate-x-*`, `rotate-y-*`, `perspective-*`, `perspective-origin-*`, `transform-3d`, `backface-hidden`; style keys `rotateX`, `rotateY`, `perspective`.
- [x] Kit: `flip()` becomes a real perspective card flip (and `cube()`).
- [x] Golden vs Chrome (`perspective.tsx`: mean per-channel error 0.6–1.5 per element). Real 3D scenes (`<Scene3D>`, glTF) stay parked as M7 until Ahmed asks.
- [ ] Left out: depth sorting inside `transform-3d` (paint order is document order; `backface-hidden` covers cards and cubes), `scale-z-*`, a `transform-origin` z. Metal and Direct3D 11 ignore the projective row (GVE renders with wgpu everywhere). Paths reaching behind the viewer aren't drawn, and their curves are approximated through their control points.

## Queued: Neon optimization run #2 (after CLI, Studio, blur and perspective are merged)
- [ ] Whole-system pass: export path incl. blur/perspective (bench scene + all templates), per-frame JS+bridge+style cost, `check`/`sheet`/`frame` latency, Studio playback fps and reload latency.
- [ ] Rules: byte-identical frames (or measured, explained changes), no complexity without a measured win, Opus review after, then `scripts/bench-check --update`.

## For optimization run #2
- [ ] Backdrop blur: each glass card ends the render pass (≈1 ms/card on llvmpipe; costly on tile-based Apple GPUs). Batch non-overlapping backdrop blurs of the same draw order into one pass break.

## At the blur-worktree merge (lead)
- [ ] docs/AGENTS.md ~163: replace "Text shadows are cheap (one more sprite per glyph per shadow)." with "Static text shadows are cheap (one more sprite per glyph per shadow); an animated shadow blur re-blurs its glyphs every few frames (under 1 ms a frame for a 160 px title at 1080p)."
- [ ] Re-run scripts/bench-check on an idle machine (blur builder saw +7.3% under concurrent builds).
- [ ] Instance size: projective transforms grew each primitive 8–18% (Quad 192→208 B, MonochromeSprite 112→128, …). Consider an index into a per-frame transform buffer so affine/untransformed primitives don't carry the matrix; measure on text-heavy scenes.
