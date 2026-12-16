# Review follow-ups (lead-tracked)

## Open
- [ ] **Rotated clips:** `overflow-hidden` on a rotated/perspective element clips to its projected bounding box, not the turned box (needs local-space clip masks). `gve check` already warns (`rotated-clip`).
- [ ] **Path gradients** don't follow element transforms (evaluated in device space).
- [ ] **Glyph atlas eviction:** regular glyph tiles are never evicted (text-shadow tiles are), so a long zoom on large text grows the atlas for the window's lifetime.
- [ ] **line-clamp ellipsis:** `line-clamp-*` cuts the last line mid-word with no "…" (CSS adds one). `check` reports it as `truncated`.
- [ ] **playbackRate per clip:** decided constant per clip (rate changes would need integrating over time, breaking "pure function of t"). Verify the jsx-runtime doc comment says so and that `gve check` warns when a media key's rate changes between frames.
- [ ] **3D known gaps:** no depth sorting inside `transform-3d` (paint order is document order; `backface-hidden` covers cards and cubes), no `scale-z-*`, no `transform-origin` z. Metal/D3D11 ignore the projective row (GVE renders with wgpu everywhere). Paths reaching behind the viewer aren't drawn.
- [ ] **Parked (M7):** real 3D scenes (`<Scene3D>`, glTF) until Ahmed asks.

## Wrap-up (next)
- [ ] Mac: build and run render + Studio on Ahmed's MacBook (needs the repo on a private GitHub remote).
- [ ] Fair HyperFrames comparison: same scenes, matched encoder settings, same machine.
- [ ] Final whole-codebase review.

## Done (kept for the record)
- M0 review: partial-output safety (temp + rename), `--range` validation, font env vars cleared; worker/concat items moot (in-process workers were removed).
- Bridge: tree kept across draws, synchronous asset loading, fonts registered on the window's text system, `render_frame(Node)`, CSS-accurate gradient angles.
- Fonts: IBM Plex Sans Light/Medium bundled; missing weights warn.
- Text shadow, element blur, backdrop blur (and batching of non-overlapping backdrop blurs, run #2).
- Perspective transforms, real `flip()`, `cube()`.
- Optimization run #2 merged; post-reboot baseline 4.21 s recorded. A per-frame transform buffer (to shrink primitives) was tried and rejected: slower on text-heavy scenes.
