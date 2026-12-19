# Studio notes: mockup

A concept video of the planned Studio notes work (tracking issue: #55), made with GVE itself. **It's a sketch of the flow, not the design to copy.** The real UI should be a lot nicer: tighter, more polished, and with the parts better connected (pins ↔ panel ↔ timeline ↔ the agent's changes).

[preview.mp4](preview.mp4) (720p, 49 s, no sound)

What it shows, in order:
1. Pause, hover an element (#51), click to pin a note and tag it (#44, #48).
2. Drag the timeline for a section note; the section loops (#45).
3. Drag a box over a crowded area and sketch an arrow (#46, #47).
4. The agent works through the notes live: each change lands in the preview, flashes, and the note comes back answered (#43, #49).
5. Hold B for before, accept the answers (#49, #44).
6. Later: `check` warnings (#50), guides (#54), slow motion (#53).

Render it: `gve new` a project, copy `scene.tsx` in, add Geist and Geist Mono (OFL, from vercel/geist) as `fonts/geist.woff2` and `fonts/geist-mono.woff2`, then `gve render scene.tsx`.
