# Review follow-ups (lead-tracked)

## Open
Open items are GitHub issues now: https://github.com/ahmed-besic/gpui-videoeditor/issues (see docs/weekly-loop.md). Parked: real 3D scenes (`<Scene3D>`, glTF, M7). Studio on the Mac is a blind-test job.

## Done (kept for the record)
- M0 review: partial-output safety (temp + rename), `--range` validation, font env vars cleared; worker/concat items moot (in-process workers were removed).
- Bridge: tree kept across draws, synchronous asset loading, fonts registered on the window's text system, `render_frame(Node)`, CSS-accurate gradient angles.
- Fonts: IBM Plex Sans Light/Medium bundled; missing weights warn.
- Text shadow, element blur, backdrop blur (and batching of non-overlapping backdrop blurs, run #2).
- Perspective transforms, real `flip()`, `cube()`.
- Optimization run #2 merged; post-reboot baseline 4.21 s recorded. A per-frame transform buffer (to shrink primitives) was tried and rejected: slower on text-heavy scenes.
