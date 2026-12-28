# Changes to GPUI in this copy

This directory is a modified copy of [zed-industries/gpui](https://github.com/zed-industries/gpui) at commit `ae352876787d` (Apache-2.0, see `LICENSE-APACHE`). The GVE project changed it as follows. Every change is a separate commit touching `vendor/gpui` (`git log -- vendor/gpui`), and new public APIs have entries in `release_notes/`.

- **Element transforms:** affine 2D transforms (translate, rotate, scale, origin) with a translation fast path, and projective (perspective) transforms through a 4×4 stack, including backface culling and CSS-ordered rotations.
- **Text:** letter spacing (also when truncating), text shadows with cached blurred glyph masks, glyph culling in local space, spaces that hang at the end of wrapped rows (alignment leaves them out), balanced wrapping (`WhiteSpace::Balance`), font families that never act as a fallback (`CosmicTextSystem::new_with_named_only_fonts`).
- **Gradients:** linear gradients with up to four stops and radial gradients (`linear_gradient_stops`, `radial_gradient`), interpolated premultiplied like CSS; the wgpu renderer evaluates them per pixel and draws two-stop linear gradients as before.
- **Grid layout:** explicit track lists of px, %, `fr` and `auto` (`GridTemplate::Tracks`), besides `repeat(n, 1fr)`.
- **Paint order:** a div can prepaint and paint its children by z-index while laying them out in their own order (`Div::child_z_indices`).
- **Effects:** backdrop blur (batched when regions don't overlap), offscreen effect layers (those that only fade and don't overlap are drawn in one pass), element blur, color filters (brightness, contrast, grayscale, saturate), each clamped like CSS, screen and multiply blend modes for layers, and opacity that fades an element and its children as one (`Style::group_opacity`).
- **Headless rendering (wgpu):** transparent clear, a reusable readback buffer, deferred readback with alternating buffers so the GPU draws the next frame while the previous one is read back, the Metal backend on macOS and the DX12 backend on Windows, and the adapter it draws with (`adapter_info`).
- **SVG rasters:** un-premultiplying a rasterized SVG looks each channel up in a table computed at compile time instead of dividing per pixel (the same bytes), and a raster can be made in square cells without the empty ones, in memory kept between calls (`SvgRenderer::render_parsed_cells`).
- **Shaders:** the wgpu, WebGL, Metal and D3D11 shaders were updated for the primitive layout changes above. Only the wgpu renderer is used and tested by GVE.
