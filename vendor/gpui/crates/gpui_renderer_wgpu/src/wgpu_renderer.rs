use crate::wgpu_effects::{
    BlurComposite, BlurPass, BlurPlan, EffectPipelines, EffectTexture, EffectTextures, MAX_LEVEL,
    mirrored_edges,
};
use crate::{CompositorGpuHint, DeviceErrorState, WgpuAtlas, WgpuContext};
use anyhow::{Context as _, Result};
use bytemuck::{Pod, Zeroable};
use gpui::{
    AtlasTextureId, BackdropBlur, BlendMode, Bounds, ColorFilter, Corners, DevicePixels,
    EffectLayer, GpuSpecs, PaintedPath, PrimitiveBatch, RoundedClip, ScaledPixels, Scene, Size,
    TransformationMatrix, get_gamma_correction_ratios, quad_depth, quad_depth_scale,
};
use gpui_util::collections::FxHashMap;
use log::warn;
#[cfg(not(target_family = "wasm"))]
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use smallvec::SmallVec;
use std::cell::RefCell;
use std::num::NonZeroU64;
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use std::thread;

const MAX_INSTANCE_BUFFER_SIZE: u64 = 256 * 1024 * 1024;

const INSTANCE_TEXTURE_TEXEL_SIZE: u64 = 16;

/// Shader variant for backends with storage buffer support.
const STORAGE_BUFFER_SHADERS: &str = concat!(
    include_str!("shaders.wgsl"),
    include_str!("shaders_storage.wgsl"),
    include_str!("shaders_effects.wgsl"),
);

/// Shader variant for adapters without storage buffers (WebGL2 and some OpenGL ES drivers).
const WEBGL_SHADERS: &str = concat!(
    include_str!("shaders.wgsl"),
    include_str!("shaders_webgl.wgsl"),
);

/// Subpixel text rendering requires dual-source blending, so it gets its own variants.
const SUBPIXEL_STORAGE_BUFFER_SHADERS: &str = concat!(
    "enable dual_source_blending;\n",
    include_str!("shaders.wgsl"),
    include_str!("shaders_storage.wgsl"),
    include_str!("shaders_subpixel.wgsl"),
);

const SUBPIXEL_WEBGL_SHADERS: &str = concat!(
    "enable dual_source_blending;\n",
    include_str!("shaders.wgsl"),
    include_str!("shaders_webgl.wgsl"),
    include_str!("shaders_subpixel.wgsl"),
);

fn least_common_multiple(left: u64, right: u64) -> u64 {
    let mut first = left;
    let mut second = right;
    while second != 0 {
        let remainder = first % second;
        first = second;
        second = remainder;
    }
    left / first * right
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlobalParams {
    viewport_size: [f32; 2],
    path_paint_base: u32,
    path_curve_base: u32,
    depth_scale: f32,
    quad_count: u32,
    premultiplied_alpha: u32,
    ramp_base: u32,
    ramp_rows: u32,
    pad: u32,
    origin: [f32; 2],
}

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// `RAMP_WIDTH` in `shaders.wgsl`.
const RAMP_WIDTH: u32 = 2048;
const RAMP_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// How many vertices a quad's triangle strip has: enough for a frame around its middle.
const QUAD_VERTICES: u32 = 10;

/// The texture that holds the colors along each of a frame's gradients, in a row each.
struct Ramps {
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    rows: u32,
}

/// How many rows of [`Ramps`] a scene takes, with its effect layers.
fn ramp_rows(scene: &Scene) -> u32 {
    let layers = scene
        .effect_layers
        .iter()
        .map(|layer| ramp_rows(&layer.scene));
    scene.ramps + layers.sum::<u32>()
}

struct DepthTexture {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PodBounds {
    origin: [f32; 2],
    size: [f32; 2],
}

impl From<Bounds<ScaledPixels>> for PodBounds {
    fn from(bounds: Bounds<ScaledPixels>) -> Self {
        Self {
            origin: [bounds.origin.x.0, bounds.origin.y.0],
            size: [bounds.size.width.0, bounds.size.height.0],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SurfaceParams {
    bounds: PodBounds,
    content_mask: PodBounds,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GammaParams {
    gamma_ratios: [f32; 4],
    grayscale_enhanced_contrast: f32,
    subpixel_enhanced_contrast: f32,
    is_bgr: u32,
    _pad: u32,
}

pub struct WgpuSurfaceConfig {
    pub size: Size<DevicePixels>,
    pub transparent: bool,
    /// Preferred presentation mode. When `Some`, the renderer will use this
    /// mode if supported by the surface, falling back to `Fifo`.
    /// When `None`, defaults to `Fifo` (VSync).
    ///
    /// Mobile platforms may prefer `Mailbox` (triple-buffering) to avoid
    /// blocking in `get_current_texture()` during lifecycle transitions.
    pub preferred_present_mode: Option<wgpu::PresentMode>,
}

struct WgpuPipelines {
    ramps: Compiled<wgpu::RenderPipeline>,
    quads: Compiled<wgpu::RenderPipeline>,
    opaque_quads: Compiled<wgpu::RenderPipeline>,
    shadows: Compiled<wgpu::RenderPipeline>,
    path_tiles: Compiled<wgpu::RenderPipeline>,
    underlines: Compiled<wgpu::RenderPipeline>,
    mono_sprites: Compiled<wgpu::RenderPipeline>,
    subpixel_sprites: Option<Compiled<wgpu::RenderPipeline>>,
    poly_sprites: Compiled<wgpu::RenderPipeline>,
    #[allow(dead_code)]
    surfaces: Compiled<wgpu::RenderPipeline>,
    /// `None` without storage buffers, which the blur shaders read their parameters from.
    effects: Option<EffectPipelines>,
    premultiplied_alpha: bool,
}

/// A shader module or pipeline, compiled when it's first used, or `early` on its own thread.
pub(crate) type Compiled<T> = Arc<LazyLock<T, Box<dyn FnOnce() -> T + Send>>>;

pub(crate) fn compiled<T: Send + Sync + 'static>(
    early: bool,
    compile: impl FnOnce() -> T + Send + 'static,
) -> Compiled<T> {
    let compiled: Compiled<T> = Arc::new(LazyLock::new(Box::new(compile)));
    if early && !cfg!(target_family = "wasm") {
        let compiled = Arc::clone(&compiled);
        thread::spawn(move || {
            LazyLock::force(&compiled);
        });
    }
    compiled
}

/// One frame allocation of instance data, ready to bind.
#[derive(Default)]
struct InstanceBinding {
    /// `None` if there are no instances.
    bind_group: Option<wgpu::BindGroup>,
    /// Index of the allocation's first instance within the bound data. Always
    /// zero on the storage-buffer path, where the binding offset already
    /// positions the array; on the texture path the shader indexes the
    /// shared instance texture absolutely, so draws must offset their
    /// instance (or vertex) ranges by this value.
    first_instance: u32,
}

#[derive(Default)]
struct PathTileBinding {
    tiles: InstanceBinding,
    paint_base: u32,
    curve_base: u32,
}

/// Where one array of instance data was written this frame.
struct InstanceAllocation {
    offset: u64,
    size: u64,
    first_instance: u32,
}

/// A scene whose instances and globals are written, and so are its effect layers'.
struct PreparedScene<'a> {
    scene: &'a Scene,
    bindings: InstanceBindings,
    globals: wgpu::BindGroup,
    /// The layers that show.
    layers: Vec<PlacedLayer<'a>>,
    /// If it's drawn alone, how many layer textures its layers are in, then those in them that
    /// share passes, and so on.
    layer_textures: Vec<usize>,
}

/// Where a scene is drawn.
struct SceneTarget<'a> {
    texture: &'a wgpu::Texture,
    view: &'a wgpu::TextureView,
    clear_color: wgpu::Color,
    size: Size<DevicePixels>,
}

/// How far the batches of a scene are drawn.
#[derive(Default)]
struct BatchCursor {
    quads: u32,
    path_tiles: usize,
}

/// An effect layer of a scene: the pixels it covers, and the layer texture (and where in it)
/// that holds them.
struct PlacedLayer<'a> {
    /// Its index in the scene.
    index: usize,
    layer: &'a EffectLayer,
    region: [i32; 4],
    texture: usize,
    at: [i32; 2],
    content: PreparedScene<'a>,
}

/// Whether a layer takes a pass of its own, rather than one it shares: with backdrop blurs in it,
/// which read what's drawn of it so far. One with layers in it does too, unless they're rounded
/// clips, which are common: elsewhere in a texture, a few of its pixels round differently.
fn draw_alone(scene: &Scene) -> bool {
    let has_clips = (scene.effect_layers.iter()).any(|layer| layer.effect.clip.is_some());
    !scene.backdrop_blurs.is_empty() || (!scene.effect_layers.is_empty() && !has_clips)
}

/// What composites the layers of a [`PreparedScene`], once they're drawn.
struct DrawnLayers {
    /// One [`BlurComposite`] per layer.
    composites: InstanceBinding,
    /// One per layer texture.
    images: SmallVec<[wgpu::BindGroup; 4]>,
}

/// The layer texture that layers that [`draw_alone`] are drawn into, one after another.
const SCRATCH_LAYER_TEXTURE: usize = 0;

/// A blurred image in the blur textures.
struct Blurred {
    view: wgpu::TextureView,
    /// Its size in texels.
    size: [i32; 2],
    /// Device pixels per texel.
    scale: f32,
}

/// What draws one or more blurred images back into a scene.
struct BlurDraw {
    composite: InstanceBinding,
    image: wgpu::BindGroup,
    count: u32,
}

#[derive(Clone, Copy)]
enum BlurStep {
    Downsample,
    Gaussian,
}

/// The atlas textures `scene` draws sprites from, including in its effect layers.
fn collect_atlas_textures(scene: &Scene, texture_ids: &mut SmallVec<[AtlasTextureId; 8]>) {
    for batch in scene.batches() {
        let texture_id = match batch {
            PrimitiveBatch::MonochromeSprites { texture_id, .. }
            | PrimitiveBatch::SubpixelSprites { texture_id, .. }
            | PrimitiveBatch::PolychromeSprites { texture_id, .. } => texture_id,
            _ => continue,
        };
        if !texture_ids.contains(&texture_id) {
            texture_ids.push(texture_id);
        }
    }
    for layer in &scene.effect_layers {
        collect_atlas_textures(&layer.scene, texture_ids);
    }
}

/// One backdrop blur placed inside a batched offscreen run.
struct BatchedBackdrop<'a> {
    blur: &'a BackdropBlur,
    /// Pixels read from the render target (`[left, top, right, bottom]`).
    read_region: [i32; 4],
    /// Pixels written to the render target (clipped by `content_mask`).
    write_region: [i32; 4],
    plan: BlurPlan,
    /// Size at each level `0..=plan.level`.
    level_sizes: [[i32; 2]; MAX_LEVEL + 1],
    /// Destination origin in `effect_level(level)[0]` (for `level >= 1`) or `effect_level(0)[1]`
    /// (for `level == 0` horizontal pass).
    level_origins: [[i32; 2]; MAX_LEVEL + 1],
    /// Destination origin in `batch_atlas` when a multi-blur run spans multiple levels.
    atlas_origin: [i32; 2],
}

#[derive(Clone, Copy)]
struct ShelfPacker {
    max_w: i32,
    max_h: i32,
    x: i32,
    y: i32,
    row_h: i32,
}

impl ShelfPacker {
    fn new([max_w, max_h]: [u32; 2]) -> Self {
        Self {
            max_w: max_w as i32,
            max_h: max_h as i32,
            x: 0,
            y: 0,
            row_h: 0,
        }
    }

    fn alloc(&mut self, [w, h]: [i32; 2]) -> Option<[i32; 2]> {
        let x = if self.x == 0 { 0 } else { self.x + 1 };
        if x + w <= self.max_w && self.y + h <= self.max_h {
            self.x = x + w;
            self.row_h = self.row_h.max(h);
            return Some([x, self.y]);
        }
        let next_y = if self.row_h == 0 {
            self.y
        } else {
            self.y + self.row_h + 1
        };
        if w <= self.max_w && next_y + h <= self.max_h {
            self.x = w;
            self.y = next_y;
            self.row_h = h;
            return Some([0, next_y]);
        }
        None
    }
}

fn regions_overlap(a: [i32; 4], b: [i32; 4]) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}

fn level_dims(size: Size<DevicePixels>, level: usize) -> [u32; 2] {
    [size.width.0, size.height.0].map(|side| (side as u32).div_ceil(1 << level))
}

/// Partitions a batch's drawable backdrop blurs into runs of mutually non-overlapping blurs
/// that fit into the scratch textures, so each run costs only one render-pass break.
fn backdrop_blur_runs<'a>(
    backdrops: &'a [BackdropBlur],
    size: Size<DevicePixels>,
) -> SmallVec<[SmallVec<[BatchedBackdrop<'a>; 4]>; 2]> {
    let mut runs: SmallVec<[SmallVec<[BatchedBackdrop<'a>; 4]>; 2]> = SmallVec::new();
    let new_packers = || {
        let levels = std::array::from_fn(|l| ShelfPacker::new(level_dims(size, l)));
        let atlas = ShelfPacker::new(level_dims(size, 0));
        (levels, atlas)
    };
    let (mut level_packers, mut atlas_packer) = new_packers();
    let mut current: SmallVec<[BatchedBackdrop<'a>; 4]> = SmallVec::new();

    for blur in backdrops {
        let bounds = backdrop_bounds(blur);
        let Some(write_region) = pixel_region(bounds.intersect(&blur.content_mask.bounds), size)
        else {
            continue;
        };
        let Some(read_region) = pixel_region(bounds, size) else {
            continue;
        };
        let plan = BlurPlan::of_backdrop(blur.blur_radius.0);
        let mut level_sizes = [[0; 2]; MAX_LEVEL + 1];
        level_sizes[0] = [
            read_region[2] - read_region[0],
            read_region[3] - read_region[1],
        ];
        for l in 1..=plan.level {
            level_sizes[l] = level_sizes[l - 1].map(|s| (s as u32).div_ceil(2) as i32);
        }

        let try_place = |levels: &mut [ShelfPacker; MAX_LEVEL + 1], atlas: &mut ShelfPacker| {
            let mut next_levels = *levels;
            let mut next_atlas = *atlas;
            let mut origins = [[0; 2]; MAX_LEVEL + 1];
            if plan.level == 0 {
                origins[0] = next_levels[0].alloc(level_sizes[0])?;
            } else {
                for l in 1..=plan.level {
                    origins[l] = next_levels[l].alloc(level_sizes[l])?;
                }
            }
            let atlas_origin = next_atlas.alloc(level_sizes[plan.level])?;
            *levels = next_levels;
            *atlas = next_atlas;
            Some((origins, atlas_origin))
        };

        let overlaps = current
            .iter()
            .any(|prev| regions_overlap(read_region, prev.write_region));
        let placed = if !overlaps {
            try_place(&mut level_packers, &mut atlas_packer)
        } else {
            None
        };
        let (level_origins, atlas_origin) = match placed {
            Some(p) => p,
            None => {
                if !current.is_empty() {
                    runs.push(std::mem::take(&mut current));
                    (level_packers, atlas_packer) = new_packers();
                }
                // A single blur always fits in fresh target-sized packers.
                try_place(&mut level_packers, &mut atlas_packer)
                    .unwrap_or(([[0; 2]; MAX_LEVEL + 1], [0, 0]))
            }
        };
        current.push(BatchedBackdrop {
            blur,
            read_region,
            write_region,
            plan,
            level_sizes,
            level_origins,
            atlas_origin,
        });
    }
    if !current.is_empty() {
        runs.push(current);
    }
    runs
}

/// Finds the layers of a scene room in layer textures that they share.
struct LayerTextures {
    size: [u32; 2],
    packers: Vec<ShelfPacker>,
}

impl LayerTextures {
    fn count(&self) -> usize {
        SCRATCH_LAYER_TEXTURE + 1 + self.packers.len()
    }

    /// The texture that holds `sides` pixels, and where in it.
    fn place(&mut self, sides: [i32; 2]) -> (usize, [i32; 2]) {
        let place = (self.packers.iter_mut().enumerate())
            .find_map(|(index, packer)| Some((index, packer.alloc(sides)?)));
        let (index, at) = place.unwrap_or_else(|| {
            let mut packer = ShelfPacker::new(self.size);
            // A region is never larger than the texture.
            let at = packer.alloc(sides).unwrap_or_default();
            self.packers.push(packer);
            (self.packers.len() - 1, at)
        });
        (SCRATCH_LAYER_TEXTURE + 1 + index, at)
    }
}

fn region_bounds([left, top, right, bottom]: [i32; 4]) -> Bounds<ScaledPixels> {
    Bounds::from_corners(
        gpui::point(ScaledPixels(left as f32), ScaledPixels(top as f32)),
        gpui::point(ScaledPixels(right as f32), ScaledPixels(bottom as f32)),
    )
}

/// The bounds of a backdrop blur's transformed box, which it reads.
fn backdrop_bounds(blur: &BackdropBlur) -> Bounds<ScaledPixels> {
    if !blur.transformation.is_affine() {
        return blur.transformation.transform_bounds(blur.bounds);
    }
    let [[xx, xy], [yx, yy]] = blur.transformation.rotation_scale;
    let [tx, ty] = blur.transformation.translation;
    let bounds = blur.bounds;
    let [first, rest @ ..] = [
        (bounds.left().0, bounds.top().0),
        (bounds.right().0, bounds.top().0),
        (bounds.left().0, bounds.bottom().0),
        (bounds.right().0, bounds.bottom().0),
    ]
    .map(|(x, y)| {
        gpui::point(
            ScaledPixels(xx * x + xy * y + tx),
            ScaledPixels(yx * x + yy * y + ty),
        )
    });
    let (min, max) = rest.iter().fold((first, first), |(min, max), corner| {
        (min.min(corner), max.max(corner))
    });
    Bounds::from_corners(min, max)
}

/// `bounds` rounded out to whole pixels within a target of `size`, as left, top, right and
/// bottom; `None` if that's empty.
fn pixel_region(bounds: Bounds<ScaledPixels>, size: Size<DevicePixels>) -> Option<[i32; 4]> {
    let left = bounds.left().0.floor().max(0.) as i32;
    let top = bounds.top().0.floor().max(0.) as i32;
    let right = (bounds.right().0.ceil() as i32).min(size.width.0);
    let bottom = (bounds.bottom().0.ceil() as i32).min(size.height.0);
    (right > left && bottom > top).then_some([left, top, right, bottom])
}

/// What lasts across the scenes of a frame while it's encoded.
struct FrameEncoder {
    /// Where the next instance data is written.
    instance_offset: u64,
    /// How many effect layers' scenes are written so far, each with its own globals.
    layers: usize,
    /// How many rows of the ramp texture the scenes so far take.
    ramps: u32,
}

fn bounds_array(bounds: Bounds<ScaledPixels>) -> [f32; 4] {
    [
        bounds.origin.x.0,
        bounds.origin.y.0,
        bounds.size.width.0,
        bounds.size.height.0,
    ]
}

struct InstanceBindings {
    quads: InstanceBinding,
    shadows: InstanceBinding,
    path_tiles: PathTileBinding,
    underlines: InstanceBinding,
    monochrome_sprites: InstanceBinding,
    subpixel_sprites: InstanceBinding,
    polychrome_sprites: InstanceBinding,
}

struct WgpuBindGroupLayouts {
    globals: wgpu::BindGroupLayout,
    instances: wgpu::BindGroupLayout,
    path_tiles: wgpu::BindGroupLayout,
    texture: wgpu::BindGroupLayout,
    surfaces: wgpu::BindGroupLayout,
}

/// Shared GPU context reference, used to coordinate device recovery across multiple windows.
pub type GpuContext = Rc<RefCell<Option<WgpuContext>>>;

enum InstanceData {
    Storage(wgpu::Buffer),
    // Used when storage buffers are unavailable. A uint texture keeps the records available to
    // both shader stages while preserving integer and floating-point bit patterns exactly.
    Texture {
        texture: wgpu::Texture,
        view: wgpu::TextureView,
        width: u32,
        height: u32,
    },
}

/// GPU resources that must be dropped together during device recovery.
struct WgpuResources {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    pipelines: WgpuPipelines,
    bind_group_layouts: WgpuBindGroupLayouts,
    atlas_sampler: wgpu::Sampler,
    atlas_texture_bind_groups: FxHashMap<AtlasTextureId, CachedTextureBindGroup>,
    globals_buffer: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    instance_data: InstanceData,
}

struct CachedTextureBindGroup {
    texture_generation: u64,
    bind_group: wgpu::BindGroup,
}

struct WgpuRendererCore {
    resources: WgpuResources,
    atlas: Arc<WgpuAtlas>,
    gamma_offset: u64,
    instance_data_capacity: u64,
    max_instance_data_size: u64,
    instance_data_alignment: u64,
    uses_texture_instance_data: bool,
    rendering_params: RenderingParameters,
    is_bgr: bool,
    dual_source_blending: bool,
    transient_attachments: bool,
    adapter_info: wgpu::AdapterInfo,
    depth_texture: Option<DepthTexture>,
    ramps: Option<Ramps>,
    /// Created the first time a frame has backdrop blurs or effect layers.
    effect_textures: Option<EffectTextures>,
    /// Globals for the scenes of effect layers, each drawn with its own; reused across frames.
    layer_globals: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    /// Read by the headless renderer to create its render target.
    #[cfg(all(not(target_family = "wasm"), any(test, feature = "headless-renderer")))]
    target_format: wgpu::TextureFormat,
    max_texture_size: u32,
}

/// GPU resources of a windowed renderer. A surface is only ever configured against the
/// device that owns `core`, so it cannot outlive it: there is no surface-only state.
enum RendererState {
    /// Frames can be drawn.
    Ready {
        surface: wgpu::Surface<'static>,
        core: WgpuRendererCore,
    },
    /// The native surface is gone (Android `TerminateWindow`, browser context loss) but
    /// the device, pipelines, and atlas remain so `replace_surface` can resume without
    /// re-uploading cached textures.
    Unconfigured { core: WgpuRendererCore },
    /// Released by `destroy`, or dropped for a device recovery that has not succeeded yet.
    Released,
}

pub struct WgpuRenderer {
    /// Shared GPU context for device recovery coordination (unused on WASM).
    #[allow(dead_code)]
    context: Option<GpuContext>,
    /// Compositor GPU hint for adapter selection (unused on WASM).
    #[allow(dead_code)]
    compositor_gpu: Option<CompositorGpuHint>,
    state: RendererState,
    surface_config: wgpu::SurfaceConfiguration,
    atlas: Arc<WgpuAtlas>,
    transparent_alpha_mode: wgpu::CompositeAlphaMode,
    opaque_alpha_mode: wgpu::CompositeAlphaMode,
    max_texture_size: u32,
    is_bgr: bool,
    failed_frame_count: u32,
    device_errors: Arc<DeviceErrorState>,
    observed_error_generation: u64,
    last_surface_error: Option<String>,
    needs_redraw: bool,
}

/// The format of a surface's textures, and the format GPUI draws into them with.
///
/// The shaders write sRGB-encoded colors, so they draw through a non-sRGB view, which stores
/// them unchanged. An sRGB view would encode them a second time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SurfaceFormats {
    texture: wgpu::TextureFormat,
    view: wgpu::TextureFormat,
}

impl SurfaceFormats {
    /// Picks the formats for a surface that supports `available` texture formats, preferring
    /// 8-bit non-sRGB formats. When the surface supports only sRGB formats, the view is their
    /// non-sRGB counterpart, if `view_formats_supported`.
    fn choose(available: &[wgpu::TextureFormat], view_formats_supported: bool) -> Option<Self> {
        let preferred = [
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba8Unorm,
        ];
        let non_srgb = preferred
            .into_iter()
            .find(|format| available.contains(format))
            .or_else(|| {
                available
                    .iter()
                    .copied()
                    .find(|format| !format.has_srgb_suffix())
            });
        if let Some(format) = non_srgb {
            return Some(Self {
                texture: format,
                view: format,
            });
        }
        let texture = *available.first()?;
        let view = if view_formats_supported {
            texture.remove_srgb_suffix()
        } else {
            texture
        };
        Some(Self { texture, view })
    }

    fn of(config: &wgpu::SurfaceConfiguration) -> Self {
        Self {
            texture: config.format,
            view: config
                .view_formats
                .first()
                .copied()
                .unwrap_or(config.format),
        }
    }

    fn view_formats(self) -> Vec<wgpu::TextureFormat> {
        if self.view == self.texture {
            Vec::new()
        } else {
            vec![self.view]
        }
    }
}

impl WgpuRenderer {
    fn core(&self) -> Option<&WgpuRendererCore> {
        match &self.state {
            RendererState::Ready { core, .. } | RendererState::Unconfigured { core } => Some(core),
            RendererState::Released => None,
        }
    }

    fn core_mut(&mut self) -> Option<&mut WgpuRendererCore> {
        match &mut self.state {
            RendererState::Ready { core, .. } | RendererState::Unconfigured { core } => Some(core),
            RendererState::Released => None,
        }
    }

    /// Creates a new WgpuRenderer from raw window handles.
    ///
    /// The `gpu_context` is a shared reference that coordinates GPU context across
    /// multiple windows. The first window to create a renderer will initialize the
    /// context; subsequent windows will share it.
    ///
    /// # Safety
    /// The caller must ensure that the window handle remains valid for the lifetime
    /// of the returned renderer.
    #[cfg(not(target_family = "wasm"))]
    pub fn new<W>(
        gpu_context: GpuContext,
        window: &W,
        config: WgpuSurfaceConfig,
        compositor_gpu: Option<CompositorGpuHint>,
    ) -> anyhow::Result<Self>
    where
        W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
    {
        let window_handle = window
            .window_handle()
            .map_err(|e| anyhow::anyhow!("Failed to get window handle: {e}"))?;

        let raw_window_handle = window_handle.as_raw();

        // An existing context's instance must create the surface, since the surface has to come
        // from the instance that selects the adapter, or wgpu panics. Without a context, the
        // first window's surface and the context come out of one call: which instance they
        // come from is decided there.
        let existing_instance = gpu_context
            .borrow()
            .as_ref()
            .map(|ctx| ctx.instance.clone());
        let (surface, new_context) = match existing_instance {
            Some(instance) => (create_surface(&instance, raw_window_handle)?, None),
            None => {
                let (surface, context) = WgpuContext::new_with_surface(
                    window,
                    |instance| create_surface(instance, raw_window_handle),
                    &config,
                    compositor_gpu,
                    false,
                )?;
                (surface, Some(context))
            }
        };

        let mut ctx_ref = gpu_context.borrow_mut();
        let surface_configured = new_context.is_some();
        let context = match new_context {
            Some(new_context) => ctx_ref.insert(new_context),
            None => {
                let context = ctx_ref.as_mut().expect("the context existed above");
                context.check_compatible_with_surface(&surface)?;
                context
            }
        };

        let atlas = Arc::new(WgpuAtlas::from_context(context));

        Self::new_internal(
            Some(Rc::clone(&gpu_context)),
            context,
            surface,
            config,
            surface_configured,
            compositor_gpu,
            atlas,
        )
    }

    #[cfg(target_family = "wasm")]
    pub fn new_from_canvas(
        context: &WgpuContext,
        canvas: &web_sys::HtmlCanvasElement,
        config: WgpuSurfaceConfig,
    ) -> anyhow::Result<Self> {
        let surface = context
            .instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
            .map_err(|e| anyhow::anyhow!("Failed to create surface: {e}"))?;
        Self::new_from_surface(context, surface, config)
    }

    #[cfg(target_family = "wasm")]
    #[allow(clippy::arc_with_non_send_sync)]
    pub fn new_from_surface(
        context: &WgpuContext,
        surface: wgpu::Surface<'static>,
        config: WgpuSurfaceConfig,
    ) -> anyhow::Result<Self> {
        let atlas = Arc::new(WgpuAtlas::from_context(context));
        Self::new_internal(None, context, surface, config, false, None, atlas)
    }

    /// Returns the surface configuration for `config`, along with the transparent and
    /// opaque alpha modes that the surface supports.
    pub(crate) fn surface_configuration(
        surface: &wgpu::Surface<'_>,
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        config: &WgpuSurfaceConfig,
    ) -> anyhow::Result<(
        wgpu::SurfaceConfiguration,
        wgpu::CompositeAlphaMode,
        wgpu::CompositeAlphaMode,
    )> {
        let surface_caps = surface.get_capabilities(adapter);
        let view_formats_supported = adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::SURFACE_VIEW_FORMATS);
        let formats = SurfaceFormats::choose(&surface_caps.formats, view_formats_supported)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Surface reports no supported texture formats for adapter {:?}",
                    adapter.get_info().name
                )
            })?;
        if formats.view.has_srgb_suffix() {
            warn!(
                "Surface only supports sRGB formats and can't be drawn through a non-sRGB view; \
                 colors will be too light"
            );
        }

        let pick_alpha_mode =
            |preferences: &[wgpu::CompositeAlphaMode]| -> anyhow::Result<wgpu::CompositeAlphaMode> {
                preferences
                    .iter()
                    .find(|p| surface_caps.alpha_modes.contains(p))
                    .copied()
                    .or_else(|| surface_caps.alpha_modes.first().copied())
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "Surface reports no supported alpha modes for adapter {:?}",
                            adapter.get_info().name
                        )
                    })
            };

        let transparent_alpha_mode = pick_alpha_mode(&[
            wgpu::CompositeAlphaMode::PreMultiplied,
            wgpu::CompositeAlphaMode::Inherit,
        ])?;

        let opaque_alpha_mode = pick_alpha_mode(&[
            wgpu::CompositeAlphaMode::Opaque,
            wgpu::CompositeAlphaMode::Inherit,
        ])?;

        let alpha_mode = if config.transparent {
            transparent_alpha_mode
        } else {
            opaque_alpha_mode
        };

        let max_texture_size = device.limits().max_texture_dimension_2d;

        let requested_width = config.size.width.0 as u32;
        let requested_height = config.size.height.0 as u32;
        let clamped_width = requested_width.min(max_texture_size);
        let clamped_height = requested_height.min(max_texture_size);

        if clamped_width != requested_width || clamped_height != requested_height {
            warn!(
                "Requested surface size ({}, {}) exceeds maximum texture dimension {}. \
                 Clamping to ({}, {}). Window content may not fill the entire window.",
                requested_width, requested_height, max_texture_size, clamped_width, clamped_height
            );
        }

        // Backdrop blurs copy what is drawn out of the frame.
        let copy_usage = surface_caps.usages & wgpu::TextureUsages::COPY_SRC;
        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | copy_usage,
            format: formats.texture,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: clamped_width.max(1),
            height: clamped_height.max(1),
            present_mode: config
                .preferred_present_mode
                .filter(|mode| surface_caps.present_modes.contains(mode))
                .unwrap_or(wgpu::PresentMode::Fifo),
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: formats.view_formats(),
        };

        Ok((surface_config, transparent_alpha_mode, opaque_alpha_mode))
    }

    fn new_internal(
        gpu_context: Option<GpuContext>,
        context: &WgpuContext,
        surface: wgpu::Surface<'static>,
        config: WgpuSurfaceConfig,
        surface_configured: bool,
        compositor_gpu: Option<CompositorGpuHint>,
        atlas: Arc<WgpuAtlas>,
    ) -> anyhow::Result<Self> {
        let (surface_config, transparent_alpha_mode, opaque_alpha_mode) =
            Self::surface_configuration(&surface, &context.adapter, &context.device, &config)?;
        // Adapter selection configures the surface with this same configuration when it
        // creates the context, so only configure it here when that did not happen.
        if !surface_configured {
            surface.configure(&context.device, &surface_config);
        }

        let surface_format = SurfaceFormats::of(&surface_config).view;
        let alpha_mode = surface_config.alpha_mode;
        let max_texture_size = context.device.limits().max_texture_dimension_2d;
        let core = WgpuRendererCore::new(context, atlas.clone(), surface_format, alpha_mode);

        Ok(Self {
            context: gpu_context,
            compositor_gpu,
            state: RendererState::Ready { surface, core },
            surface_config,
            atlas,
            transparent_alpha_mode,
            opaque_alpha_mode,
            max_texture_size,
            is_bgr: false,
            failed_frame_count: 0,
            device_errors: Arc::clone(context.errors()),
            observed_error_generation: 0,
            last_surface_error: None,
            needs_redraw: false,
        })
    }
}

impl WgpuRendererCore {
    fn create_bind_group_layouts(
        device: &wgpu::Device,
        uses_texture_instance_data: bool,
    ) -> WgpuBindGroupLayouts {
        let globals =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("globals_layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<GlobalParams>() as u64
                            ),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<GammaParams>() as u64
                            ),
                        },
                        count: None,
                    },
                ],
            });

        let instance_data_entry = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: if uses_texture_instance_data {
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Uint,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                }
            } else {
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                }
            },
            count: None,
        };

        let instances = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("instances_layout"),
            entries: &[instance_data_entry],
        });

        // Path tiles read their curves and paints too. The texture transport
        // reads all three from the one instance texture.
        let path_tiles = if uses_texture_instance_data {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("path_tiles_layout"),
                entries: &[instance_data_entry],
            })
        } else {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("path_tiles_layout"),
                entries: &[
                    instance_data_entry,
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        ..instance_data_entry
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        ..instance_data_entry
                    },
                ],
            })
        };

        let texture = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("texture_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let surfaces = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("surfaces_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(
                            std::mem::size_of::<SurfaceParams>() as u64
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        WgpuBindGroupLayouts {
            globals,
            instances,
            path_tiles,
            texture,
            surfaces,
        }
    }

    fn create_instance_texture(
        device: &wgpu::Device,
        requested_capacity: u64,
        max_texture_dimension: u32,
    ) -> (InstanceData, u64) {
        let texel_count = requested_capacity.div_ceil(INSTANCE_TEXTURE_TEXEL_SIZE);
        let width = texel_count.min(u64::from(max_texture_dimension)).max(1) as u32;
        let height = texel_count
            .div_ceil(u64::from(width))
            .min(u64::from(max_texture_dimension))
            .max(1) as u32;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("instance_texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let capacity = u64::from(width) * u64::from(height) * INSTANCE_TEXTURE_TEXEL_SIZE;
        (
            InstanceData::Texture {
                texture,
                view,
                width,
                height,
            },
            capacity,
        )
    }

    fn create_pipelines(
        device: &wgpu::Device,
        layouts: &WgpuBindGroupLayouts,
        surface_format: wgpu::TextureFormat,
        alpha_mode: wgpu::CompositeAlphaMode,
        dual_source_blending: bool,
        uses_texture_instance_data: bool,
    ) -> WgpuPipelines {
        // Diagnostic guard: verify the device actually has
        // DUAL_SOURCE_BLENDING. We have a crash report (ZED-5G1) where a
        // feature mismatch caused a wgpu-hal abort, but we haven't
        // identified the code path that produces the mismatch. This
        // guard prevents the crash and logs more evidence.
        // Remove this check once:
        // a) We find and fix the root cause, or
        // b) There are no reports of this warning appearing for some time.
        let device_has_feature = device
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING);
        if dual_source_blending && !device_has_feature {
            log::error!(
                "BUG: dual_source_blending flag is true but device does not \
                 have DUAL_SOURCE_BLENDING enabled (device features: {:?}). \
                 Falling back to mono text rendering. Please report this at \
                 https://github.com/zed-industries/zed/issues",
                device.features(),
            );
        }
        let dual_source_blending = dual_source_blending && device_has_feature;

        let (shader_source, subpixel_shader_source) = if uses_texture_instance_data {
            (WEBGL_SHADERS, SUBPIXEL_WEBGL_SHADERS)
        } else {
            (STORAGE_BUFFER_SHADERS, SUBPIXEL_STORAGE_BUFFER_SHADERS)
        };
        let compile_module = |label: &'static str, source: &'static str| {
            let device = device.clone();
            compiled(false, move || {
                device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(label),
                    source: wgpu::ShaderSource::Wgsl(source.into()),
                })
            })
        };
        let shader_module = compile_module("gpui_shaders", shader_source);

        let premultiplied_alpha = alpha_mode == wgpu::CompositeAlphaMode::PreMultiplied;
        let blend_mode = if premultiplied_alpha {
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING
        } else {
            wgpu::BlendState::ALPHA_BLENDING
        };

        let color_target = wgpu::ColorTargetState {
            format: surface_format,
            blend: Some(blend_mode),
            write_mask: wgpu::ColorWrites::ALL,
        };

        let create_pipeline =
            |name: &'static str,
             vs_entry: &'static str,
             fs_entry: &'static str,
             globals_layout: &wgpu::BindGroupLayout,
             data_layout: &wgpu::BindGroupLayout,
             texture_layout: Option<&wgpu::BindGroupLayout>,
             topology: wgpu::PrimitiveTopology,
             color_target: wgpu::ColorTargetState,
             depth_write_enabled: bool,
             module: &Compiled<wgpu::ShaderModule>| {
                let mut bind_group_layouts = vec![Some(globals_layout), Some(data_layout)];
                bind_group_layouts.extend(texture_layout.map(Some));
                let pipeline_layout =
                    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some(&format!("{name}_layout")),
                        bind_group_layouts: &bind_group_layouts,
                        immediate_size: 0,
                    });

                // What nearly every frame draws with. The rest may never be used.
                let early = match name {
                    "quads" | "opaque_quads" | "shadows" | "mono_sprites" | "poly_sprites" => true,
                    "path_tiles" => device.adapter_info().device_type != wgpu::DeviceType::Cpu,
                    _ => false,
                };
                let (device, module) = (device.clone(), module.clone());
                compiled(early, move || {
                    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                        label: Some(name),
                        layout: Some(&pipeline_layout),
                        vertex: wgpu::VertexState {
                            module: &module,
                            entry_point: Some(vs_entry),
                            buffers: &[],
                            compilation_options: wgpu::PipelineCompilationOptions::default(),
                        },
                        fragment: Some(wgpu::FragmentState {
                            module: &module,
                            entry_point: Some(fs_entry),
                            targets: &[Some(color_target.clone())],
                            compilation_options: wgpu::PipelineCompilationOptions::default(),
                        }),
                        primitive: wgpu::PrimitiveState {
                            topology,
                            strip_index_format: None,
                            front_face: wgpu::FrontFace::Ccw,
                            cull_mode: None,
                            polygon_mode: wgpu::PolygonMode::Fill,
                            unclipped_depth: false,
                            conservative: false,
                        },
                        depth_stencil: Some(wgpu::DepthStencilState {
                            format: DEPTH_FORMAT,
                            depth_write_enabled: Some(depth_write_enabled),
                            depth_compare: Some(wgpu::CompareFunction::Greater),
                            stencil: wgpu::StencilState::default(),
                            bias: wgpu::DepthBiasState::default(),
                        }),
                        multisample: wgpu::MultisampleState::default(),
                        multiview_mask: None,
                        cache: None,
                    })
                })
            };

        let quads = create_pipeline(
            "quads",
            "vs_quad",
            "fs_quad",
            &layouts.globals,
            &layouts.instances,
            Some(&layouts.texture),
            wgpu::PrimitiveTopology::TriangleStrip,
            color_target.clone(),
            false,
            &shader_module,
        );

        let opaque_quads = create_pipeline(
            "opaque_quads",
            "vs_opaque_quad",
            "fs_opaque_quad",
            &layouts.globals,
            &layouts.instances,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            wgpu::ColorTargetState {
                format: surface_format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            },
            true,
            &shader_module,
        );

        let shadows = create_pipeline(
            "shadows",
            "vs_shadow",
            "fs_shadow",
            &layouts.globals,
            &layouts.instances,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            color_target.clone(),
            false,
            &shader_module,
        );

        let path_tiles = create_pipeline(
            "path_tiles",
            "vs_path_tile",
            "fs_path_tile",
            &layouts.globals,
            &layouts.path_tiles,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            color_target.clone(),
            false,
            &shader_module,
        );

        let underlines = create_pipeline(
            "underlines",
            "vs_underline",
            "fs_underline",
            &layouts.globals,
            &layouts.instances,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            color_target.clone(),
            false,
            &shader_module,
        );

        let mono_sprites = create_pipeline(
            "mono_sprites",
            "vs_mono_sprite",
            "fs_mono_sprite",
            &layouts.globals,
            &layouts.instances,
            Some(&layouts.texture),
            wgpu::PrimitiveTopology::TriangleStrip,
            color_target.clone(),
            false,
            &shader_module,
        );

        let subpixel_sprites = if dual_source_blending {
            let subpixel_module = compile_module("gpui_subpixel_shaders", subpixel_shader_source);
            let subpixel_blend = wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Src1,
                    dst_factor: wgpu::BlendFactor::OneMinusSrc1,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
            };

            Some(create_pipeline(
                "subpixel_sprites",
                "vs_mono_sprite",
                "fs_subpixel_sprite",
                &layouts.globals,
                &layouts.instances,
                Some(&layouts.texture),
                wgpu::PrimitiveTopology::TriangleStrip,
                wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(subpixel_blend),
                    write_mask: wgpu::ColorWrites::COLOR,
                },
                false,
                &subpixel_module,
            ))
        } else {
            None
        };

        let poly_sprites = create_pipeline(
            "poly_sprites",
            "vs_poly_sprite",
            "fs_poly_sprite",
            &layouts.globals,
            &layouts.instances,
            Some(&layouts.texture),
            wgpu::PrimitiveTopology::TriangleStrip,
            color_target.clone(),
            false,
            &shader_module,
        );

        let surfaces = create_pipeline(
            "surfaces",
            "vs_surface",
            "fs_surface",
            &layouts.globals,
            &layouts.surfaces,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            color_target,
            false,
            &shader_module,
        );

        let effects = (!uses_texture_instance_data).then(|| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("effects_layout"),
                bind_group_layouts: &[
                    Some(&layouts.globals),
                    Some(&layouts.instances),
                    Some(&layouts.texture),
                ],
                immediate_size: 0,
            });
            EffectPipelines::new(
                device,
                &shader_module,
                &layout,
                surface_format,
                DEPTH_FORMAT,
            )
        });

        let ramps_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ramps_layout"),
            bind_group_layouts: &[Some(&layouts.globals), Some(&layouts.instances)],
            immediate_size: 0,
        });
        let ramps = {
            let (device, module) = (device.clone(), shader_module.clone());
            compiled(false, move || {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("ramps"),
                    layout: Some(&ramps_layout),
                    vertex: wgpu::VertexState {
                        module: &module,
                        entry_point: Some("vs_ramp"),
                        buffers: &[],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &module,
                        entry_point: Some("fs_ramp"),
                        targets: &[Some(RAMP_FORMAT.into())],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleStrip,
                        ..Default::default()
                    },
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                })
            })
        };

        WgpuPipelines {
            ramps,
            quads,
            opaque_quads,
            shadows,
            path_tiles,
            underlines,
            mono_sprites,
            subpixel_sprites,
            poly_sprites,
            surfaces,
            effects,
            premultiplied_alpha,
        }
    }
}

impl WgpuRenderer {
    /// Records the new drawable size and reconfigures the surface when one is present.
    /// The size is kept even without GPU resources so that recovery restores it.
    pub fn update_drawable_size(&mut self, size: Size<DevicePixels>) {
        let width = size.width.0 as u32;
        let height = size.height.0 as u32;

        if width == self.surface_config.width && height == self.surface_config.height {
            return;
        }

        let clamped_width = width.min(self.max_texture_size);
        let clamped_height = height.min(self.max_texture_size);
        if clamped_width != width || clamped_height != height {
            warn!(
                "Requested surface size ({}, {}) exceeds maximum texture dimension {}. \
                 Clamping to ({}, {}). Window content may not fill the entire window.",
                width, height, self.max_texture_size, clamped_width, clamped_height
            );
        }
        self.surface_config.width = clamped_width.max(1);
        self.surface_config.height = clamped_height.max(1);

        if let RendererState::Ready { surface, core } = &self.state {
            surface.configure(&core.resources.device, &self.surface_config);
        }
    }

    pub fn set_subpixel_layout(&mut self, is_bgr: bool) {
        self.is_bgr = is_bgr;
        if let Some(core) = self.core_mut() {
            core.is_bgr = is_bgr;
        }
    }

    pub fn update_transparency(&mut self, transparent: bool) {
        let new_alpha_mode = if transparent {
            self.transparent_alpha_mode
        } else {
            self.opaque_alpha_mode
        };
        if new_alpha_mode == self.surface_config.alpha_mode {
            return;
        }
        self.surface_config.alpha_mode = new_alpha_mode;
        let format = SurfaceFormats::of(&self.surface_config).view;

        let Some(core) = self.core_mut() else {
            return;
        };
        core.rebuild_pipelines(format, new_alpha_mode);

        if let RendererState::Ready { surface, core } = &self.state {
            surface.configure(&core.resources.device, &self.surface_config);
        }
    }

    #[allow(dead_code)]
    pub fn viewport_size(&self) -> Size<DevicePixels> {
        Size {
            width: DevicePixels(self.surface_config.width as i32),
            height: DevicePixels(self.surface_config.height as i32),
        }
    }

    pub fn sprite_atlas(&self) -> &Arc<WgpuAtlas> {
        &self.atlas
    }

    pub fn supports_dual_source_blending(&self) -> bool {
        self.core().is_some_and(|core| core.dual_source_blending)
    }

    /// Returns `None` once GPU resources have been released by `destroy` or a pending
    /// device recovery.
    pub fn gpu_specs(&self) -> Option<GpuSpecs> {
        let adapter_info = &self.core()?.adapter_info;
        Some(GpuSpecs {
            is_software_emulated: adapter_info.device_type == wgpu::DeviceType::Cpu,
            device_name: adapter_info.name.clone(),
            driver_name: adapter_info.driver.clone(),
            driver_info: adapter_info.driver_info.clone(),
        })
    }

    pub fn max_texture_size(&self) -> u32 {
        self.max_texture_size
    }

    pub fn draw(&mut self, scene: &Scene) -> bool {
        #[cfg(target_family = "wasm")]
        if self.device_lost() {
            if matches!(self.state, RendererState::Ready { .. }) {
                log::error!(
                    "Browser graphics context was lost; rendering has stopped. Reload the page to recover."
                );
                self.unconfigure_surface();
            }
            return false;
        }

        // Bail out early if the surface has been unconfigured (e.g. during
        // Android background/rotation transitions).  Attempting to acquire
        // a texture from an unconfigured surface can block indefinitely on
        // some drivers (Adreno).
        let RendererState::Ready { surface, core } = &mut self.state else {
            return false;
        };

        if let Some(error) = self.last_surface_error.take().or_else(|| {
            self.device_errors
                .observe_error(&mut self.observed_error_generation)
        }) {
            self.failed_frame_count += 1;
            log::error!(
                "GPU error during frame (failure {} of 10): {error}",
                self.failed_frame_count
            );

            // TBD. Does retrying more actually help?
            if self.failed_frame_count > 10 {
                panic!("Too many consecutive GPU errors. Last error: {error}");
            } else if self.failed_frame_count > 5 {
                self.atlas.clear();
                self.needs_redraw = true;
                self.failed_frame_count = 0;
                return false;
            }
        } else {
            self.failed_frame_count = 0;
        }

        let frame = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                // Textures must be destroyed before the surface can be reconfigured.
                drop(frame);
                surface.configure(&core.resources.device, &self.surface_config);
                return false;
            }
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
                surface.configure(&core.resources.device, &self.surface_config);
                return false;
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return false;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                self.last_surface_error = Some("Surface texture validation error".to_string());
                return false;
            }
        };

        // The acquired texture is the authority on frame dimensions; the surface
        // configuration is only a request.
        let size = Size {
            width: DevicePixels(frame.texture.width() as i32),
            height: DevicePixels(frame.texture.height() as i32),
        };
        let frame_view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(SurfaceFormats::of(&self.surface_config).view),
            ..Default::default()
        });
        if let Err(error) = core.render_frame(
            scene,
            &frame.texture,
            &frame_view,
            size,
            wgpu::Color::TRANSPARENT,
            None,
        ) {
            log::error!("{error:#}");
            return false;
        }

        core.resources.queue.present(frame);
        #[cfg(not(target_family = "wasm"))]
        if core.atlas.take_dropped_textures() {
            core.atlas.schedule_reclaim_poll();
        }
        true
    }
}

impl WgpuRendererCore {
    fn new(
        context: &WgpuContext,
        atlas: Arc<WgpuAtlas>,
        target_format: wgpu::TextureFormat,
        alpha_mode: wgpu::CompositeAlphaMode,
    ) -> Self {
        let device = Arc::clone(&context.device);
        let queue = Arc::clone(&context.queue);
        let rendering_params = RenderingParameters::new();
        let uses_texture_instance_data = context.uses_texture_instance_data();
        let dual_source_blending = context.supports_dual_source_blending();
        let bind_group_layouts =
            Self::create_bind_group_layouts(&device, uses_texture_instance_data);
        let pipelines = Self::create_pipelines(
            &device,
            &bind_group_layouts,
            target_format,
            alpha_mode,
            dual_source_blending,
            uses_texture_instance_data,
        );
        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("atlas_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform_alignment = device.limits().min_uniform_buffer_offset_alignment as u64;
        let globals_size = std::mem::size_of::<GlobalParams>() as u64;
        let gamma_size = std::mem::size_of::<GammaParams>() as u64;
        let gamma_offset = globals_size.next_multiple_of(uniform_alignment);
        let globals_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals_buffer"),
            size: gamma_offset + gamma_size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (
            instance_data,
            instance_data_capacity,
            max_instance_data_size,
            instance_data_alignment,
        ) = if uses_texture_instance_data {
            let max_texture_dimension = device.limits().max_texture_dimension_2d;
            let max_instance_data_size = (u64::from(max_texture_dimension).pow(2)
                * INSTANCE_TEXTURE_TEXEL_SIZE)
                .min(MAX_INSTANCE_BUFFER_SIZE);
            let initial_capacity = (2 * 1024 * 1024).min(max_instance_data_size);
            let (instance_data, capacity) =
                Self::create_instance_texture(&device, initial_capacity, max_texture_dimension);
            (
                instance_data,
                capacity,
                max_instance_data_size,
                INSTANCE_TEXTURE_TEXEL_SIZE,
            )
        } else {
            let max_buffer_size = device
                .limits()
                .max_buffer_size
                .min(device.limits().max_storage_buffer_binding_size)
                .min(MAX_INSTANCE_BUFFER_SIZE);
            let initial_capacity = (2 * 1024 * 1024).min(max_buffer_size);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("instance_buffer"),
                size: initial_capacity,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            (
                InstanceData::Storage(buffer),
                initial_capacity,
                max_buffer_size,
                device.limits().min_storage_buffer_offset_alignment as u64,
            )
        };
        let globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals_bind_group"),
            layout: &bind_group_layouts.globals,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &globals_buffer,
                        offset: 0,
                        size: NonZeroU64::new(globals_size),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &globals_buffer,
                        offset: gamma_offset,
                        size: NonZeroU64::new(gamma_size),
                    }),
                },
            ],
        });
        let max_texture_size = device.limits().max_texture_dimension_2d;

        Self {
            resources: WgpuResources {
                device,
                queue,
                pipelines,
                bind_group_layouts,
                atlas_sampler,
                atlas_texture_bind_groups: FxHashMap::default(),
                globals_buffer,
                globals_bind_group,
                instance_data,
            },
            atlas,
            gamma_offset,
            instance_data_capacity,
            max_instance_data_size,
            instance_data_alignment,
            uses_texture_instance_data,
            rendering_params,
            is_bgr: false,
            dual_source_blending,
            transient_attachments: context.supports_transient_attachments(),
            adapter_info: context.adapter.get_info(),
            depth_texture: None,
            ramps: None,
            effect_textures: None,
            layer_globals: Vec::new(),
            #[cfg(all(not(target_family = "wasm"), any(test, feature = "headless-renderer")))]
            target_format,
            max_texture_size,
        }
    }

    fn resources(&self) -> &WgpuResources {
        &self.resources
    }

    fn rebuild_pipelines(
        &mut self,
        surface_format: wgpu::TextureFormat,
        alpha_mode: wgpu::CompositeAlphaMode,
    ) {
        self.resources.pipelines = Self::create_pipelines(
            &self.resources.device,
            &self.resources.bind_group_layouts,
            surface_format,
            alpha_mode,
            self.dual_source_blending,
            self.uses_texture_instance_data,
        );
    }

    fn resources_mut(&mut self) -> &mut WgpuResources {
        &mut self.resources
    }

    fn render_frame(
        &mut self,
        scene: &Scene,
        target: &wgpu::Texture,
        target_view: &wgpu::TextureView,
        size: Size<DevicePixels>,
        clear_color: wgpu::Color,
        queries: Option<&mut (dyn FrameQueries + 'static)>,
    ) -> Result<()> {
        let encoder =
            self.render_frame_encoder(scene, target, target_view, size, clear_color, queries)?;
        self.resources()
            .queue
            .submit(std::iter::once(encoder.finish()));
        Ok(())
    }

    fn render_frame_encoder(
        &mut self,
        scene: &Scene,
        target: &wgpu::Texture,
        target_view: &wgpu::TextureView,
        size: Size<DevicePixels>,
        clear_color: wgpu::Color,
        queries: Option<&mut (dyn FrameQueries + 'static)>,
    ) -> Result<wgpu::CommandEncoder> {
        anyhow::ensure!(
            size.width.0 > 0 && size.height.0 > 0,
            "invalid render target size: {size:?}"
        );
        anyhow::ensure!(
            size.width.0 as u32 <= self.max_texture_size
                && size.height.0 as u32 <= self.max_texture_size,
            "render target size {size:?} exceeds maximum texture dimension {}",
            self.max_texture_size
        );

        self.atlas.before_frame();

        let gamma_params = GammaParams {
            gamma_ratios: self.rendering_params.gamma_ratios,
            grayscale_enhanced_contrast: self.rendering_params.grayscale_enhanced_contrast,
            subpixel_enhanced_contrast: self.rendering_params.subpixel_enhanced_contrast,
            is_bgr: self.is_bgr as u32,
            _pad: 0,
        };
        self.resources.queue.write_buffer(
            &self.resources.globals_buffer,
            self.gamma_offset,
            bytemuck::bytes_of(&gamma_params),
        );

        self.record_frame(scene, target, target_view, size, clear_color, queries)
            .inspect_err(|_| {
                // Queue writes are staged before encoding; flush them even if the frame fails.
                self.resources.queue.submit(std::iter::empty());
            })
    }

    fn record_frame(
        &mut self,
        scene: &Scene,
        target: &wgpu::Texture,
        frame_view: &wgpu::TextureView,
        size: Size<DevicePixels>,
        clear_color: wgpu::Color,
        mut queries: Option<&mut (dyn FrameQueries + 'static)>,
    ) -> Result<wgpu::CommandEncoder> {
        let mut instance_offset = 0;
        let instance_bindings = self.write_scene_instances(scene, &mut instance_offset)?;
        self.ensure_ramps(ramp_rows(scene))?;
        let globals = self.scene_globals(scene, &instance_bindings, size, 0, [0, 0]);
        self.resources().queue.write_buffer(
            &self.resources().globals_buffer,
            0,
            bytemuck::bytes_of(&globals),
        );
        self.prepare_texture_bind_groups(scene);
        self.ensure_depth_texture(size);
        if scene.has_effects() {
            self.ensure_effect_textures(size);
        }
        // Quads are written first, so their instance indices are their
        // indices in `scene.quads` on both transports, which the quad depths
        // rely on.
        debug_assert_eq!(instance_bindings.quads.first_instance, 0);

        let mut encoder =
            self.resources()
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("main_encoder"),
                });
        let mut frame = FrameEncoder {
            instance_offset,
            layers: 0,
            ramps: scene.ramps,
        };
        let mut layer_textures = Vec::new();
        let layers = self.prepare_layers(&mut frame, scene, size, 0, &mut layer_textures)?;
        let layer_textures = layer_textures.iter().map(LayerTextures::count).collect();
        let prepared = PreparedScene {
            scene,
            bindings: instance_bindings,
            globals: self.resources().globals_bind_group.clone(),
            layers,
            layer_textures,
        };
        self.draw_ramps(&mut encoder, &prepared, &mut queries)?;
        let target = SceneTarget {
            texture: target,
            view: frame_view,
            clear_color,
            size,
        };
        let layers = self.draw_layers(
            &mut encoder,
            &mut frame,
            &mut queries,
            &[&prepared],
            &prepared.layer_textures,
            size,
            0,
        )?;
        let layers = layers.first().and_then(Option::as_ref);
        self.encode_scene(
            &mut encoder,
            &mut frame,
            &mut queries,
            &prepared,
            layers,
            target,
        )?;
        Ok(encoder)
    }

    /// Finds the effect layers of a scene that show a place in the layer textures of their
    /// `nesting`, and writes what they draw. Layers nested as deep share the textures, up from
    /// the nesting below the one that's drawn alone.
    fn prepare_layers<'a>(
        &mut self,
        frame: &mut FrameEncoder,
        scene: &'a Scene,
        size: Size<DevicePixels>,
        nesting: usize,
        textures: &mut Vec<LayerTextures>,
    ) -> Result<Vec<PlacedLayer<'a>>> {
        let mut layers = Vec::new();
        if scene.effect_layers.is_empty() {
            return Ok(layers);
        }
        if textures.len() == nesting {
            textures.push(LayerTextures {
                size: level_dims(size, 0),
                packers: Vec::new(),
            });
        }
        // The last one drawn into the scratch texture can stay there.
        let stays = (scene.effect_layers.iter())
            .rposition(|layer| draw_alone(&layer.scene))
            .filter(|_| nesting == 0);
        if self.resources().pipelines.effects.is_none() {
            return Ok(layers);
        }
        for (index, layer) in scene.effect_layers.iter().enumerate() {
            let visible = layer.bounds.intersect(&layer.effect.content_mask.bounds);
            let (Some(_), Some(region)) = (
                pixel_region(visible, size),
                pixel_region(layer.bounds, size),
            ) else {
                continue;
            };
            let [left, top, right, bottom] = region;
            let (texture, at) = match stays == Some(index) {
                true => (SCRATCH_LAYER_TEXTURE, [left, top]),
                false => textures[nesting].place([right - left, bottom - top]),
            };
            let scene = &layer.scene;
            let bindings = self.write_scene_instances(scene, &mut frame.instance_offset)?;
            let origin = match draw_alone(scene) {
                true => [0, 0],
                false => [left - at[0], top - at[1]],
            };
            let globals = self.scene_globals(scene, &bindings, size, frame.ramps, origin);
            let globals = self.layer_globals(frame.layers, &globals);
            frame.layers += 1;
            frame.ramps += scene.ramps;
            let mut own_textures = Vec::new();
            let layers_in_it = match draw_alone(scene) {
                true => self.prepare_layers(frame, scene, size, 0, &mut own_textures)?,
                false => self.prepare_layers(frame, scene, size, nesting + 1, textures)?,
            };
            layers.push(PlacedLayer {
                index,
                layer,
                region,
                texture,
                at,
                content: PreparedScene {
                    scene,
                    bindings,
                    globals,
                    layers: layers_in_it,
                    layer_textures: own_textures.iter().map(LayerTextures::count).collect(),
                },
            });
        }
        Ok(layers)
    }

    fn scene_globals(
        &self,
        scene: &Scene,
        bindings: &InstanceBindings,
        size: Size<DevicePixels>,
        ramp_base: u32,
        origin: [i32; 2],
    ) -> GlobalParams {
        GlobalParams {
            viewport_size: [size.width.0 as f32, size.height.0 as f32],
            path_paint_base: bindings.path_tiles.paint_base,
            path_curve_base: bindings.path_tiles.curve_base,
            depth_scale: quad_depth_scale(scene.quads.len()),
            quad_count: scene.quads.len() as u32,
            premultiplied_alpha: self.resources().pipelines.premultiplied_alpha as u32,
            ramp_base,
            ramp_rows: self.ramps.as_ref().map_or(1, |ramps| ramps.rows),
            pad: 0,
            origin: origin.map(|side| side as f32),
        }
    }

    /// A globals bind group for the scene of an effect layer, the `index`th drawn this frame:
    /// its own globals, since every buffer write lands before the frame runs, and the frame's
    /// gamma parameters.
    fn layer_globals(&mut self, index: usize, globals: &GlobalParams) -> wgpu::BindGroup {
        while self.layer_globals.len() <= index {
            let resources = self.resources();
            let size = std::mem::size_of::<GlobalParams>() as u64;
            let buffer = resources.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("layer_globals_buffer"),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = resources
                .device
                .create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("layer_globals_bind_group"),
                    layout: &resources.bind_group_layouts.globals,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &resources.globals_buffer,
                                offset: self.gamma_offset,
                                size: NonZeroU64::new(std::mem::size_of::<GammaParams>() as u64),
                            }),
                        },
                    ],
                });
            self.layer_globals.push((buffer, bind_group));
        }
        let (buffer, bind_group) = &self.layer_globals[index];
        self.resources()
            .queue
            .write_buffer(buffer, 0, bytemuck::bytes_of(globals));
        bind_group.clone()
    }

    fn write_scene_instances(
        &mut self,
        scene: &Scene,
        instance_offset: &mut u64,
    ) -> Result<InstanceBindings> {
        self.write_instances(scene, instance_offset)
            .with_context(|| {
                format!(
                    "scene too large: {} paths, {} shadows, {} quads, {} underlines, {} monochrome sprites, {} subpixel sprites, {} polychrome sprites",
                    scene.paths.len(),
                    scene.shadows.len(),
                    scene.quads.len(),
                    scene.underlines.len(),
                    scene.monochrome_sprites.len(),
                    scene.subpixel_sprites.len(),
                    scene.polychrome_sprites.len(),
                )
            })
    }

    /// Draws a scene, whose effect layers are drawn, into its target: in one render pass, unless
    /// it has backdrop blurs, each of which ends the pass, for drawing offscreen.
    fn encode_scene(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &mut FrameEncoder,
        queries: &mut Option<&mut (dyn FrameQueries + 'static)>,
        prepared: &PreparedScene<'_>,
        layers: Option<&DrawnLayers>,
        target: SceneTarget<'_>,
    ) -> Result<()> {
        let PreparedScene {
            scene,
            bindings,
            globals,
            ..
        } = prepared;
        let SceneTarget {
            texture: target,
            view: target_view,
            clear_color,
            size,
        } = target;
        let load = wgpu::LoadOp::Clear(clear_color);
        let depth_view = self
            .depth_texture
            .as_ref()
            .context("depth texture missing")?
            .view
            .clone();
        let can_blur = self.can_blur(target);
        // Opaque quads are drawn first in each pass, so a pass draws those before its end,
        // which is how many quads are drawn before what ends it.
        let pass_ends = Self::pass_end_quad_cursors(scene, can_blur, size);
        let quad_count = scene.quads.len() as u32;
        // The opaque quad pass draws front to back, so its instances count quads from the last.
        let opaque_quads = |pass: usize| {
            let start = pass
                .checked_sub(1)
                .map_or(0, |previous| pass_ends[previous]);
            let end = pass_ends.get(pass).copied().unwrap_or(quad_count);
            quad_count - end..quad_count - start
        };
        let mut pass_index = 0;

        let mut pass = self.begin_scene_pass(encoder, target_view, &depth_view, load, queries);
        pass.set_bind_group(0, globals, &[]);
        self.draw_instances(
            &bindings.quads,
            &self.resources().pipelines.opaque_quads,
            opaque_quads(pass_index),
            &mut pass,
        );

        let mut cursor = BatchCursor::default();
        for batch in scene.batches() {
            let PrimitiveBatch::BackdropBlurs(range) = batch else {
                self.draw_batch(batch, prepared, layers, size, &mut cursor, &mut pass)?;
                continue;
            };
            if !can_blur {
                continue;
            }
            // Each non-overlapping run of backdrop blurs ends the pass to draw offscreen, then
            // is composited at the start of the next, after its share of opaque quads.
            for run in backdrop_blur_runs(&scene.backdrop_blurs[range], size) {
                Self::end_pass(pass, queries);
                let composite = self.blur_backdrop_run(
                    encoder,
                    &mut frame.instance_offset,
                    queries,
                    globals,
                    &run,
                    target,
                    size,
                )?;
                pass_index += 1;
                pass = self.begin_scene_pass(
                    encoder,
                    target_view,
                    &depth_view,
                    wgpu::LoadOp::Load,
                    queries,
                );
                pass.set_bind_group(0, globals, &[]);
                self.draw_instances(
                    &bindings.quads,
                    &self.resources().pipelines.opaque_quads,
                    opaque_quads(pass_index),
                    &mut pass,
                );
                Self::set_batch_depth(scene, &cursor, size, &mut pass);
                self.draw_composites(
                    &composite.composite,
                    &composite.image,
                    0..composite.count,
                    BlendMode::Normal,
                    &mut pass,
                )?;
            }
        }
        Self::end_pass(pass, queries);
        Ok(())
    }

    /// Leaves the depth of what's drawn next to the quad shaders, which give each quad its own.
    fn set_quad_depths(size: Size<DevicePixels>, pass: &mut wgpu::RenderPass<'_>) {
        let (width, height) = (size.width.0 as f32, size.height.0 as f32);
        pass.set_viewport(0.0, 0.0, width, height, 0.0, 1.0);
    }

    /// Puts what's drawn next above the quads drawn so far: halfway to the next one, whose depth
    /// a perspective division can round down.
    fn set_batch_depth(
        scene: &Scene,
        cursor: &BatchCursor,
        size: Size<DevicePixels>,
        pass: &mut wgpu::RenderPass<'_>,
    ) {
        let scale = quad_depth_scale(scene.quads.len());
        let depth = quad_depth(cursor.quads, scale) - scale / 2.;
        let (width, height) = (size.width.0 as f32, size.height.0 as f32);
        pass.set_viewport(0.0, 0.0, width, height, depth, depth);
    }

    /// Draws a batch of a scene, unless it's backdrop blurs. `layers` are the scene's effect
    /// layers, if it has any.
    fn draw_batch(
        &self,
        batch: PrimitiveBatch,
        prepared: &PreparedScene<'_>,
        layers: Option<&DrawnLayers>,
        size: Size<DevicePixels>,
        cursor: &mut BatchCursor,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Result<()> {
        let PreparedScene {
            scene, bindings, ..
        } = prepared;
        let pipelines = &self.resources().pipelines;
        if matches!(&batch, PrimitiveBatch::Quads(_)) {
            Self::set_quad_depths(size, pass);
        } else {
            Self::set_batch_depth(scene, cursor, size, pass);
        }
        match batch {
            PrimitiveBatch::Quads(range) => {
                cursor.quads += range.len() as u32;
                let ramps = self.ramps.as_ref().context("ramp texture missing")?;
                let first = bindings.quads.first_instance;
                let Range { start, end } = instance_range(range);
                pass.set_pipeline(&pipelines.quads);
                pass.set_bind_group(1, &bindings.quads.bind_group, &[]);
                pass.set_bind_group(2, &ramps.bind_group, &[]);
                pass.draw(0..QUAD_VERTICES, first + start..first + end);
            }
            PrimitiveBatch::Shadows(range) => self.draw_instances(
                &bindings.shadows,
                &pipelines.shadows,
                instance_range(range),
                pass,
            ),
            PrimitiveBatch::Paths(range) => {
                let start = cursor.path_tiles;
                cursor.path_tiles += scene.paths[range]
                    .iter()
                    .map(PaintedPath::tile_count)
                    .sum::<usize>();
                self.draw_instances(
                    &bindings.path_tiles.tiles,
                    &pipelines.path_tiles,
                    instance_range(start..cursor.path_tiles),
                    pass,
                )
            }
            PrimitiveBatch::Underlines(range) => self.draw_instances(
                &bindings.underlines,
                &pipelines.underlines,
                instance_range(range),
                pass,
            ),
            PrimitiveBatch::MonochromeSprites { texture_id, range } => self.draw_sprites(
                &bindings.monochrome_sprites,
                texture_id,
                &pipelines.mono_sprites,
                instance_range(range),
                pass,
            )?,
            PrimitiveBatch::SubpixelSprites { texture_id, range } => self.draw_sprites(
                &bindings.subpixel_sprites,
                texture_id,
                pipelines
                    .subpixel_sprites
                    .as_ref()
                    .unwrap_or(&pipelines.mono_sprites),
                instance_range(range),
                pass,
            )?,
            PrimitiveBatch::PolychromeSprites { texture_id, range } => self.draw_sprites(
                &bindings.polychrome_sprites,
                texture_id,
                &pipelines.poly_sprites,
                instance_range(range),
                pass,
            )?,
            PrimitiveBatch::EffectLayers(range) => {
                let Some(drawn) = layers else {
                    return Ok(());
                };
                let [mut start, end] = [range.start, range.end]
                    .map(|end| prepared.layers.partition_point(|placed| placed.index < end));
                let together = |a: &PlacedLayer<'_>, b: &PlacedLayer<'_>| {
                    let normal = |placed: &PlacedLayer<'_>| {
                        placed.layer.effect.blend_mode == BlendMode::Normal
                    };
                    a.texture == b.texture && normal(a) && normal(b)
                };
                for run in prepared.layers[start..end].chunk_by(together) {
                    let end = start + run.len();
                    self.draw_composites(
                        &drawn.composites,
                        &drawn.images[run[0].texture],
                        start as u32..end as u32,
                        run[0].layer.effect.blend_mode,
                        pass,
                    )?;
                    start = end;
                }
            }
            // Surfaces are macOS-only for video playback and are not implemented by the WGPU
            // renderer. Native views are only composited by the Metal renderer.
            PrimitiveBatch::Surfaces(_)
            | PrimitiveBatch::NativeViews(_)
            | PrimitiveBatch::BackdropBlurs(_) => {}
        }
        Ok(())
    }

    /// Draws the colors along each gradient of a scene's quads and its layers' into their rows.
    fn draw_ramps(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        prepared: &PreparedScene<'_>,
        queries: &mut Option<&mut (dyn FrameQueries + 'static)>,
    ) -> Result<()> {
        if ramp_rows(prepared.scene) == 0 {
            return Ok(());
        }
        let ramps = self.ramps.as_ref().context("ramp texture missing")?;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ramp_pass"),
            timestamp_writes: queries
                .as_deref_mut()
                .and_then(|queries| queries.timestamp_writes()),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &ramps.view,
                resolve_target: None,
                ops: wgpu::Operations {
                    // Every row that's read is drawn, so nothing has to be cleared.
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            ..Default::default()
        });
        if let Some(queries) = queries.as_deref_mut() {
            queries.pass_began(&mut pass);
        }
        let mut scenes = vec![prepared];
        while let Some(prepared) = scenes.pop() {
            if prepared.scene.ramps > 0 {
                pass.set_bind_group(0, &prepared.globals, &[]);
                self.draw_instances(
                    &prepared.bindings.quads,
                    &self.resources().pipelines.ramps,
                    instance_range(0..prepared.scene.quads.len()),
                    &mut pass,
                );
            }
            scenes.extend(prepared.layers.iter().map(|placed| &placed.content));
        }
        if let Some(queries) = queries.as_deref_mut() {
            queries.pass_ending(&mut pass);
        }
        Ok(())
    }

    /// Makes room for `rows` gradients.
    fn ensure_ramps(&mut self, rows: u32) -> Result<()> {
        if self.ramps.as_ref().is_some_and(|ramps| ramps.rows >= rows) {
            return Ok(());
        }
        anyhow::ensure!(
            rows <= self.max_texture_size,
            "scene too large: {rows} different gradients, at most {}",
            self.max_texture_size
        );
        let rows = rows.next_power_of_two().max(16).min(self.max_texture_size);
        let texture = self
            .resources()
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("ramp_texture"),
                size: wgpu::Extent3d {
                    width: RAMP_WIDTH,
                    height: rows,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: RAMP_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.create_texture_bind_group("ramp_bind_group", &view);
        self.ramps = Some(Ramps {
            view,
            bind_group,
            rows,
        });
        Ok(())
    }

    fn begin_scene_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        load: wgpu::LoadOp<wgpu::Color>,
        queries: &mut Option<&mut (dyn FrameQueries + 'static)>,
    ) -> wgpu::RenderPass<'static> {
        let mut pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("main_pass"),
                timestamp_writes: queries
                    .as_deref_mut()
                    .and_then(|queries| queries.timestamp_writes()),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                // Depth only orders what one pass draws: everything a later pass draws is
                // above what earlier ones did.
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            })
            .forget_lifetime();
        if let Some(queries) = queries.as_deref_mut() {
            queries.pass_began(&mut pass);
        }
        pass
    }

    fn end_pass(
        mut pass: wgpu::RenderPass<'static>,
        queries: &mut Option<&mut (dyn FrameQueries + 'static)>,
    ) {
        if let Some(queries) = queries.as_deref_mut() {
            queries.pass_ending(&mut pass);
        }
    }

    /// Whether backdrop blurs can be drawn into `target`: they copy from it, and are drawn
    /// with storage buffers.
    fn can_blur(&self, target: &wgpu::Texture) -> bool {
        self.resources().pipelines.effects.is_some()
            && target.usage().contains(wgpu::TextureUsages::COPY_SRC)
    }

    /// How many quads are drawn before each run of backdrop blurs that ends a pass.
    fn pass_end_quad_cursors(
        scene: &Scene,
        can_blur: bool,
        size: Size<DevicePixels>,
    ) -> SmallVec<[u32; 4]> {
        let mut cursors = SmallVec::new();
        if scene.backdrop_blurs.is_empty() || !can_blur {
            return cursors;
        }
        let mut quad_cursor = 0;
        for batch in scene.batches() {
            match batch {
                PrimitiveBatch::Quads(range) => quad_cursor += range.len() as u32,
                PrimitiveBatch::BackdropBlurs(range) => {
                    let breaks = backdrop_blur_runs(&scene.backdrop_blurs[range], size).len();
                    cursors.extend(std::iter::repeat_n(quad_cursor, breaks));
                }
                _ => {}
            }
        }
        cursors
    }

    /// Draws the effect layers of `scenes` into layer textures, and blurs them, and returns what
    /// composites each scene's, if it has any. The layers in them that don't [`draw_alone`] are
    /// drawn first, all together.
    #[allow(clippy::too_many_arguments)]
    fn draw_layers(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &mut FrameEncoder,
        queries: &mut Option<&mut (dyn FrameQueries + 'static)>,
        scenes: &[&PreparedScene<'_>],
        layer_textures: &[usize],
        size: Size<DevicePixels>,
        nesting: usize,
    ) -> Result<Vec<Option<DrawnLayers>>> {
        let Some((&texture_count, textures_in_them)) = layer_textures.split_first() else {
            return Ok(scenes.iter().map(|_| None).collect());
        };
        let together: Vec<_> = (scenes.iter().flat_map(|scene| &scene.layers))
            .filter(|placed| !draw_alone(placed.content.scene))
            .collect();
        let contents: Vec<_> = together.iter().map(|placed| &placed.content).collect();
        let drawn = self.draw_layers(
            encoder,
            frame,
            queries,
            &contents,
            textures_in_them,
            size,
            nesting + 1,
        )?;
        let together: Vec<_> = together.into_iter().zip(drawn).collect();

        let device = self.resources.device.clone();
        let effects = self
            .effect_textures
            .as_mut()
            .context("effect textures missing")?;
        let textures: SmallVec<[EffectTexture; 4]> = (0..texture_count)
            .map(|index| effects.layer(&device, nesting, index).clone())
            .collect();
        for (index, texture) in textures.iter().enumerate() {
            let mut layers = (together.iter())
                .filter(|(placed, _)| placed.texture == index)
                .peekable();
            if layers.peek().is_some() {
                self.draw_plain_layers(encoder, queries, layers, texture, size)?;
            }
        }
        let images: SmallVec<[wgpu::BindGroup; 4]> = (textures.iter())
            .map(|texture| self.create_texture_bind_group("layer_bind_group", &texture.view))
            .collect();

        let mut drawn = Vec::with_capacity(scenes.len());
        for scene in scenes {
            let mut composites = Vec::with_capacity(scene.layers.len());
            for placed in &scene.layers {
                let texture = &textures[placed.texture];
                let content = &placed.content;
                if draw_alone(content.scene) {
                    let layers_in_it = self.draw_layers(
                        encoder,
                        frame,
                        queries,
                        &[content],
                        &content.layer_textures,
                        size,
                        nesting + 1,
                    )?;
                    let layers_in_it = layers_in_it.first().and_then(Option::as_ref);
                    let scratch = &textures[SCRATCH_LAYER_TEXTURE];
                    let target = SceneTarget {
                        texture: &scratch.texture,
                        view: &scratch.view,
                        clear_color: wgpu::Color::TRANSPARENT,
                        size,
                    };
                    self.encode_scene(encoder, frame, queries, content, layers_in_it, target)?;
                    if placed.texture != SCRATCH_LAYER_TEXTURE {
                        Self::copy_from_scratch(encoder, placed, scratch, texture);
                    }
                }
                composites
                    .push(self.composite_layer(encoder, frame, queries, placed, texture, size)?);
            }
            if composites.is_empty() {
                drawn.push(None);
                continue;
            }
            let offset = &mut frame.instance_offset;
            drawn.push(Some(DrawnLayers {
                composites: self.write_instance_binding("layer_composites", offset, &composites)?,
                images: images.clone(),
            }));
        }
        Ok(drawn)
    }

    /// Copies a layer drawn into the scratch texture, where it is in the scene, to its place.
    fn copy_from_scratch(
        encoder: &mut wgpu::CommandEncoder,
        placed: &PlacedLayer<'_>,
        scratch: &EffectTexture,
        texture: &EffectTexture,
    ) {
        let [left, top, right, bottom] = placed.region;
        let place = |texture, [x, y]: [i32; 2]| wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: x as u32,
                y: y as u32,
                z: 0,
            },
            aspect: wgpu::TextureAspect::All,
        };
        encoder.copy_texture_to_texture(
            place(&scratch.texture, [left, top]),
            place(&texture.texture, placed.at),
            wgpu::Extent3d {
                width: (right - left) as u32,
                height: (bottom - top) as u32,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Draws layers into a texture they share, in one pass. Each comes with the layers in it,
    /// drawn.
    fn draw_plain_layers<'a>(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queries: &mut Option<&mut (dyn FrameQueries + 'static)>,
        layers: impl Iterator<Item = &'a (&'a PlacedLayer<'a>, Option<DrawnLayers>)>,
        texture: &EffectTexture,
        size: Size<DevicePixels>,
    ) -> Result<()> {
        let depth = self
            .depth_texture
            .as_ref()
            .context("depth texture missing")?;
        let clear = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        let mut pass = self.begin_scene_pass(encoder, &texture.view, &depth.view, clear, queries);
        for (placed, layers_in_it) in layers {
            let content = &placed.content;
            let ([x, y], [left, top, right, bottom]) = (placed.at, placed.region);
            let [x, y, width, height] = [x, y, right - left, bottom - top].map(|v| v as u32);
            pass.set_scissor_rect(x, y, width, height);
            Self::set_quad_depths(size, &mut pass);
            pass.set_bind_group(0, &content.globals, &[]);
            self.draw_instances(
                &content.bindings.quads,
                &self.resources().pipelines.opaque_quads,
                instance_range(0..content.scene.quads.len()),
                &mut pass,
            );
            let mut cursor = BatchCursor::default();
            for batch in content.scene.batches() {
                let layers_in_it = layers_in_it.as_ref();
                self.draw_batch(batch, content, layers_in_it, size, &mut cursor, &mut pass)?;
            }
        }
        Self::end_pass(pass, queries);
        Ok(())
    }

    /// Blurs a layer that's drawn, if it's blurred, and returns what composites it.
    fn composite_layer(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &mut FrameEncoder,
        queries: &mut Option<&mut (dyn FrameQueries + 'static)>,
        placed: &PlacedLayer<'_>,
        texture: &EffectTexture,
        size: Size<DevicePixels>,
    ) -> Result<BlurComposite> {
        let &PlacedLayer {
            layer, region, at, ..
        } = placed;
        let [left, top, right, bottom] = region;
        let (mut region_size, mut level_scale) = ([right - left, bottom - top], 1.);
        if layer.effect.blur_radius.0 > 0. {
            let globals = self.resources().globals_bind_group.clone();
            let blurred = self.encode_blur(
                encoder,
                &mut frame.instance_offset,
                queries,
                &globals,
                &texture.view,
                at,
                region_size,
                BlurPlan::of_layer(layer.effect.blur_radius.0),
                // Where the target cut the layer off, what's past its edge is drawn as a
                // reflection of what's before it, rather than nothing, so an oversized
                // blurred background doesn't fade at the frame's edges.
                mirrored_edges([
                    layer.bounds.left().0 < 0.,
                    layer.bounds.top().0 < 0.,
                    layer.bounds.right().0 > size.width.0 as f32,
                    layer.bounds.bottom().0 > size.height.0 as f32,
                ]),
                // Over the layer, which isn't needed anymore.
                Some((&texture.view, at)),
            )?;
            (region_size, level_scale) = (blurred.size, blurred.scale);
        }
        let shown = region_bounds(region);
        let clip = layer.effect.clip.unwrap_or(RoundedClip {
            bounds: shown,
            corner_radii: Corners::default(),
            transformation: TransformationMatrix::unit(),
        });
        let radii = clip.corner_radii;
        Ok(BlurComposite {
            bounds: bounds_array(clip.bounds),
            content_mask: bounds_array(layer.effect.content_mask.bounds.intersect(&shown)),
            corner_radii: [
                radii.top_left.0,
                radii.top_right.0,
                radii.bottom_right.0,
                radii.bottom_left.0,
            ],
            rotation_scale: clip.transformation.rotation_scale,
            translation: clip.transformation.translation,
            perspective: clip.transformation.perspective,
            w: clip.transformation.w,
            pad: 0.,
            region_origin: [
                left as f32 + layer.effect.offset.x.0,
                top as f32 + layer.effect.offset.y.0,
            ],
            region_size: region_size.map(|side| side as f32),
            level_scale,
            opacity: layer.effect.opacity,
            atlas_origin: at.map(|side| side as f32),
            pad2: [0.; 2],
            color_filter: layer.effect.color_filter.amounts(),
        })
    }

    fn ensure_effect_textures(&mut self, size: Size<DevicePixels>) {
        let Some(format) = self
            .resources()
            .pipelines
            .effects
            .as_ref()
            .map(|e| e.format)
        else {
            return;
        };
        if !self
            .effect_textures
            .as_ref()
            .is_some_and(|textures| textures.is_for(size, format))
        {
            self.effect_textures = Some(EffectTextures::new(size, format));
        }
    }

    fn effect_level(&mut self, level: usize) -> Result<[EffectTexture; 2]> {
        let device = self.resources.device.clone();
        let textures = self
            .effect_textures
            .as_mut()
            .context("blur textures missing")?;
        Ok(textures.level(&device, level).clone())
    }

    fn effect_batch_atlas(&mut self) -> Result<EffectTexture> {
        let device = self.resources.device.clone();
        let textures = self
            .effect_textures
            .as_mut()
            .context("blur textures missing")?;
        Ok(textures.batch_atlas(&device).clone())
    }

    /// Copies and blurs a run of mutually non-overlapping backdrop blurs in one offscreen trip,
    /// returning a single instanced composite draw.
    #[allow(clippy::too_many_arguments)]
    fn blur_backdrop_run(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        instance_offset: &mut u64,
        queries: &mut Option<&mut (dyn FrameQueries + 'static)>,
        globals: &wgpu::BindGroup,
        run: &[BatchedBackdrop<'_>],
        target: &wgpu::Texture,
        size: Size<DevicePixels>,
    ) -> Result<BlurDraw> {
        if let [only] = run {
            return self.blur_backdrop(
                encoder,
                instance_offset,
                queries,
                globals,
                only.blur,
                target,
                size,
            );
        }

        let [copy, _] = self.effect_level(0)?;
        for item in run {
            let [left, top, right, bottom] = item.read_region;
            let origin = wgpu::Origin3d {
                x: left as u32,
                y: top as u32,
                z: 0,
            };
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: target,
                    mip_level: 0,
                    origin,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &copy.texture,
                    mip_level: 0,
                    origin,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: (right - left) as u32,
                    height: (bottom - top) as u32,
                    depth_or_array_layers: 1,
                },
            );
        }

        let max_level = run.iter().map(|i| i.plan.level).max().unwrap_or(0);
        let shared_level = run
            .first()
            .map(|first| first.plan.level)
            .filter(|&l| l > 0 && run.iter().all(|i| i.plan.level == l));

        let mut passes: SmallVec<[BlurPass; 8]> = SmallVec::new();
        for level in 1..=max_level {
            let [src, _] = self.effect_level(level - 1)?;
            let [dst, _] = self.effect_level(level)?;
            let dst_texture_size = self.effect_level_size(level)?;
            passes.clear();
            for item in run.iter().filter(|i| i.plan.level >= level) {
                let src_origin = if level == 1 {
                    [item.read_region[0], item.read_region[1]]
                } else {
                    item.level_origins[level - 1]
                };
                passes.push(BlurPass {
                    dst_size: item.level_sizes[level].map(|s| s as f32),
                    dst_texture_size,
                    src_origin,
                    src_size: item.level_sizes[level - 1],
                    direction: [0, 0],
                    sigma: item.plan.sigma,
                    radius: item.plan.radius(),
                    edges: mirrored_edges([true; 4]),
                    dst_origin: item.level_origins[level],
                    pad: 0,
                });
            }
            if !passes.is_empty() {
                self.blur_passes(
                    encoder,
                    instance_offset,
                    queries,
                    globals,
                    BlurStep::Downsample,
                    &src.view,
                    &dst.view,
                    &passes,
                )?;
            }
        }

        let (result_view, result_texture_size) = match shared_level {
            Some(level) => {
                let [res, _] = self.effect_level(level)?;
                (res.view, self.effect_level_size(level)?)
            }
            None => (self.effect_batch_atlas()?.view, self.effect_level_size(0)?),
        };

        for level in 0..=max_level {
            let [src_level, across] = self.effect_level(level)?;
            let level_tex_size = self.effect_level_size(level)?;
            passes.clear();
            for item in run.iter().filter(|i| i.plan.level == level) {
                let src_origin = if level == 0 {
                    [item.read_region[0], item.read_region[1]]
                } else {
                    item.level_origins[level]
                };
                passes.push(BlurPass {
                    dst_size: item.level_sizes[level].map(|s| s as f32),
                    dst_texture_size: level_tex_size,
                    src_origin,
                    src_size: item.level_sizes[level],
                    direction: [1, 0],
                    sigma: item.plan.sigma,
                    radius: item.plan.radius(),
                    edges: mirrored_edges([true; 4]),
                    dst_origin: item.level_origins[level],
                    pad: 0,
                });
            }
            if passes.is_empty() {
                continue;
            }
            self.blur_passes(
                encoder,
                instance_offset,
                queries,
                globals,
                BlurStep::Gaussian,
                &src_level.view,
                &across.view,
                &passes,
            )?;

            passes.clear();
            for item in run.iter().filter(|i| i.plan.level == level) {
                let dst_origin = if shared_level.is_some() {
                    item.level_origins[level]
                } else {
                    item.atlas_origin
                };
                passes.push(BlurPass {
                    dst_size: item.level_sizes[level].map(|s| s as f32),
                    dst_texture_size: result_texture_size,
                    src_origin: item.level_origins[level],
                    src_size: item.level_sizes[level],
                    direction: [0, 1],
                    sigma: item.plan.sigma,
                    radius: item.plan.radius(),
                    edges: mirrored_edges([true; 4]),
                    dst_origin,
                    pad: 0,
                });
            }
            self.blur_passes(
                encoder,
                instance_offset,
                queries,
                globals,
                BlurStep::Gaussian,
                &across.view,
                &result_view,
                &passes,
            )?;
        }

        let composites: SmallVec<[BlurComposite; 8]> = run
            .iter()
            .map(|item| {
                let blur = item.blur;
                let atlas_origin = if shared_level.is_some() {
                    item.level_origins[item.plan.level]
                } else {
                    item.atlas_origin
                };
                BlurComposite {
                    bounds: bounds_array(blur.bounds),
                    content_mask: bounds_array(blur.content_mask.bounds),
                    corner_radii: [
                        blur.corner_radii.top_left.0,
                        blur.corner_radii.top_right.0,
                        blur.corner_radii.bottom_right.0,
                        blur.corner_radii.bottom_left.0,
                    ],
                    rotation_scale: blur.transformation.rotation_scale,
                    translation: blur.transformation.translation,
                    perspective: blur.transformation.perspective,
                    w: blur.transformation.w,
                    pad: 0.,
                    region_origin: [item.read_region[0] as f32, item.read_region[1] as f32],
                    region_size: item.level_sizes[item.plan.level].map(|side| side as f32),
                    level_scale: (1 << item.plan.level) as f32,
                    opacity: blur.opacity,
                    atlas_origin: atlas_origin.map(|side| side as f32),
                    pad2: [0.; 2],
                    color_filter: ColorFilter::default().amounts(),
                }
            })
            .collect();
        Ok(BlurDraw {
            composite: self.write_instance_binding(
                "blur_composite_bind_group",
                instance_offset,
                &composites,
            )?,
            image: self.create_texture_bind_group("blurred_bind_group", &result_view),
            count: composites.len() as u32,
        })
    }

    /// Copies what is drawn under `blur` out of `target` and blurs it, returning what draws
    /// it back, or `None` if it's outside the target.
    #[allow(clippy::too_many_arguments)]
    fn blur_backdrop(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        instance_offset: &mut u64,
        queries: &mut Option<&mut (dyn FrameQueries + 'static)>,
        globals: &wgpu::BindGroup,
        blur: &BackdropBlur,
        target: &wgpu::Texture,
        size: Size<DevicePixels>,
    ) -> Result<BlurDraw> {
        let [left, top, right, bottom] =
            pixel_region(backdrop_bounds(blur), size).context("backdrop blur off the target")?;
        let region_size = [right - left, bottom - top];

        let [copy, _] = self.effect_level(0)?;
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: target,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: left as u32,
                    y: top as u32,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &copy.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: region_size[0] as u32,
                height: region_size[1] as u32,
                depth_or_array_layers: 1,
            },
        );
        let blurred = self.encode_blur(
            encoder,
            instance_offset,
            queries,
            globals,
            &copy.view,
            [0, 0],
            region_size,
            BlurPlan::of_backdrop(blur.blur_radius.0),
            mirrored_edges([true; 4]),
            None,
        )?;
        let composite = BlurComposite {
            bounds: bounds_array(blur.bounds),
            content_mask: bounds_array(blur.content_mask.bounds),
            corner_radii: [
                blur.corner_radii.top_left.0,
                blur.corner_radii.top_right.0,
                blur.corner_radii.bottom_right.0,
                blur.corner_radii.bottom_left.0,
            ],
            rotation_scale: blur.transformation.rotation_scale,
            translation: blur.transformation.translation,
            perspective: blur.transformation.perspective,
            w: blur.transformation.w,
            pad: 0.,
            region_origin: [left as f32, top as f32],
            region_size: blurred.size.map(|side| side as f32),
            level_scale: blurred.scale,
            opacity: blur.opacity,
            atlas_origin: [0., 0.],
            pad2: [0.; 2],
            color_filter: ColorFilter::default().amounts(),
        };
        Ok(BlurDraw {
            composite: self.write_instance_binding(
                "blur_composite_bind_group",
                instance_offset,
                &[composite],
            )?,
            image: self.create_texture_bind_group("blurred_bind_group", &blurred.view),
            count: 1,
        })
    }

    /// Blurs `size` texels of `source` from `origin` into the blur textures, or as large as the
    /// frame, into `result` at a position.
    #[allow(clippy::too_many_arguments)]
    fn encode_blur(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        instance_offset: &mut u64,
        queries: &mut Option<&mut (dyn FrameQueries + 'static)>,
        globals: &wgpu::BindGroup,
        source: &wgpu::TextureView,
        origin: [i32; 2],
        size: [i32; 2],
        plan: BlurPlan,
        edges: u32,
        result: Option<(&wgpu::TextureView, [i32; 2])>,
    ) -> Result<Blurred> {
        let mut pass = BlurPass {
            dst_size: [0.; 2],
            dst_texture_size: [0.; 2],
            src_origin: origin,
            src_size: size,
            direction: [0, 0],
            sigma: plan.sigma,
            radius: plan.radius(),
            edges,
            dst_origin: [0, 0],
            pad: 0,
        };
        let mut source = source.clone();
        for level in 1..=plan.level {
            let [halved, _] = self.effect_level(level)?;
            pass.dst_size = pass.src_size.map(|side| (side as u32).div_ceil(2) as f32);
            pass.dst_texture_size = self.effect_level_size(level)?;
            self.blur_pass(
                encoder,
                instance_offset,
                queries,
                globals,
                BlurStep::Downsample,
                &source,
                &halved.view,
                pass,
            )?;
            source = halved.view;
            pass.src_origin = [0, 0];
            pass.src_size = pass.dst_size.map(|side| side as i32);
        }

        let [
            EffectTexture { view: blurred, .. },
            EffectTexture { view: across, .. },
        ] = self.effect_level(plan.level)?;
        pass.dst_size = pass.src_size.map(|side| side as f32);
        pass.dst_texture_size = self.effect_level_size(plan.level)?;
        let mut blur_along = |renderer: &mut Self, from, to, params| {
            let step = BlurStep::Gaussian;
            renderer.blur_pass(
                encoder,
                instance_offset,
                queries,
                globals,
                step,
                from,
                to,
                params,
            )
        };
        let direction = [1, 0];
        blur_along(self, &source, &across, BlurPass { direction, ..pass })?;
        let direction = [0, 1];
        pass = BlurPass {
            src_origin: [0, 0],
            direction,
            ..pass
        };
        if let Some((_, at)) = result {
            pass.dst_origin = at;
            pass.dst_texture_size = self.effect_level_size(0)?;
        }
        let blurred = result.map_or(blurred, |(view, _)| view.clone());
        blur_along(self, &across, &blurred, pass)?;
        Ok(Blurred {
            view: blurred,
            size: pass.src_size,
            scale: (1 << plan.level) as f32,
        })
    }

    fn effect_level_size(&self, level: usize) -> Result<[f32; 2]> {
        let textures = self
            .effect_textures
            .as_ref()
            .context("blur textures missing")?;
        Ok(textures.level_size(level).map(|side| side as f32))
    }

    #[allow(clippy::too_many_arguments)]
    fn blur_pass(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        instance_offset: &mut u64,
        queries: &mut Option<&mut (dyn FrameQueries + 'static)>,
        globals: &wgpu::BindGroup,
        step: BlurStep,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        params: BlurPass,
    ) -> Result<()> {
        self.blur_passes(
            encoder,
            instance_offset,
            queries,
            globals,
            step,
            source,
            target,
            &[params],
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn blur_passes(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        instance_offset: &mut u64,
        queries: &mut Option<&mut (dyn FrameQueries + 'static)>,
        globals: &wgpu::BindGroup,
        step: BlurStep,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        passes: &[BlurPass],
    ) -> Result<()> {
        let params =
            self.write_instance_binding("blur_pass_bind_group", instance_offset, passes)?;
        let image = self.create_texture_bind_group("blur_source_bind_group", source);
        let pipelines = self
            .resources()
            .pipelines
            .effects
            .as_ref()
            .context("blur pipelines missing")?;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("blur_pass"),
            timestamp_writes: queries
                .as_deref_mut()
                .and_then(|queries| queries.timestamp_writes()),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            ..Default::default()
        });
        if let Some(queries) = queries.as_deref_mut() {
            queries.pass_began(&mut pass);
        }
        pass.set_pipeline(match step {
            BlurStep::Downsample => &pipelines.blur_downsample,
            BlurStep::Gaussian => &pipelines.blur_gaussian,
        });
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, &params.bind_group, &[]);
        pass.set_bind_group(2, &image, &[]);
        pass.draw(0..4, 0..passes.len() as u32);
        if let Some(queries) = queries.as_deref_mut() {
            queries.pass_ending(&mut pass);
        }
        Ok(())
    }

    fn draw_composites(
        &self,
        composites: &InstanceBinding,
        image: &wgpu::BindGroup,
        instances: Range<u32>,
        blend_mode: BlendMode,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Result<()> {
        let pipelines = self
            .resources()
            .pipelines
            .effects
            .as_ref()
            .context("blur pipelines missing")?;
        let draws = match blend_mode {
            BlendMode::Normal => std::slice::from_ref(&pipelines.blur_composite),
            BlendMode::Screen => std::slice::from_ref(&pipelines.screen_composite),
            BlendMode::Multiply => &pipelines.multiply_composite,
        };
        pass.set_bind_group(1, &composites.bind_group, &[]);
        pass.set_bind_group(2, image, &[]);
        for pipeline in draws {
            pass.set_pipeline(pipeline);
            pass.draw(0..4, instances.clone());
        }
        Ok(())
    }

    fn ensure_depth_texture(&mut self, size: Size<DevicePixels>) {
        let width = size.width.0 as u32;
        let height = size.height.0 as u32;
        if let Some(depth_texture) = &self.depth_texture
            && depth_texture.texture.width() == width
            && depth_texture.texture.height() == height
        {
            return;
        }
        let usage = if self.transient_attachments {
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TRANSIENT_ATTACHMENT
        } else {
            wgpu::TextureUsages::RENDER_ATTACHMENT
        };
        let texture = self
            .resources()
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("depth_texture"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.depth_texture = Some(DepthTexture { texture, view });
    }

    fn write_instances(
        &mut self,
        scene: &Scene,
        instance_offset: &mut u64,
    ) -> Result<InstanceBindings> {
        Ok(InstanceBindings {
            quads: self.write_instance_binding(
                "quads_bind_group",
                instance_offset,
                &scene.quads,
            )?,
            shadows: self.write_instance_binding(
                "shadows_bind_group",
                instance_offset,
                &scene.shadows,
            )?,
            path_tiles: self.write_path_tiles(scene, instance_offset)?,
            underlines: self.write_instance_binding(
                "underlines_bind_group",
                instance_offset,
                &scene.underlines,
            )?,
            monochrome_sprites: self.write_instance_binding(
                "monochrome_sprites_bind_group",
                instance_offset,
                &scene.monochrome_sprites,
            )?,
            subpixel_sprites: self.write_instance_binding(
                "subpixel_sprites_bind_group",
                instance_offset,
                &scene.subpixel_sprites,
            )?,
            polychrome_sprites: self.write_instance_binding(
                "polychrome_sprites_bind_group",
                instance_offset,
                &scene.polychrome_sprites,
            )?,
        })
    }

    fn create_texture_bind_group(
        &self,
        label: &str,
        texture_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let resources = self.resources();
        resources
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &resources.bind_group_layouts.texture,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(texture_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&resources.atlas_sampler),
                    },
                ],
            })
    }

    fn prepare_texture_bind_groups(&mut self, scene: &Scene) {
        let mut texture_ids = SmallVec::<[AtlasTextureId; 8]>::new();
        collect_atlas_textures(scene, &mut texture_ids);

        self.resources_mut()
            .atlas_texture_bind_groups
            .retain(|texture_id, _| texture_ids.contains(texture_id));

        for texture_id in texture_ids {
            let Some(texture_info) = self.atlas.get_texture_info(texture_id) else {
                self.resources_mut()
                    .atlas_texture_bind_groups
                    .remove(&texture_id);
                continue;
            };
            let is_current = self
                .resources()
                .atlas_texture_bind_groups
                .get(&texture_id)
                .is_some_and(|cached| cached.texture_generation == texture_info.generation);
            if is_current {
                continue;
            }

            let bind_group =
                self.create_texture_bind_group("atlas_texture_bind_group", &texture_info.view);
            self.resources_mut().atlas_texture_bind_groups.insert(
                texture_id,
                CachedTextureBindGroup {
                    texture_generation: texture_info.generation,
                    bind_group,
                },
            );
        }
    }

    fn draw_instances(
        &self,
        instances: &InstanceBinding,
        pipeline: &wgpu::RenderPipeline,
        range: Range<u32>,
        pass: &mut wgpu::RenderPass<'_>,
    ) {
        if range.is_empty() {
            return;
        }
        pass.set_pipeline(pipeline);
        pass.set_bind_group(1, &instances.bind_group, &[]);
        pass.draw(
            0..4,
            instances.first_instance + range.start..instances.first_instance + range.end,
        );
    }

    fn draw_sprites(
        &self,
        sprite_instances: &InstanceBinding,
        texture_id: AtlasTextureId,
        pipeline: &wgpu::RenderPipeline,
        range: Range<u32>,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Result<()> {
        if range.is_empty() {
            return Ok(());
        }
        let resources = self.resources();
        // The atlas has released this texture; the batch belongs to a stale
        // paint that will be replaced once its view re-renders.
        let Some(texture) = resources.atlas_texture_bind_groups.get(&texture_id) else {
            return Ok(());
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(1, &sprite_instances.bind_group, &[]);
        pass.set_bind_group(2, &texture.bind_group, &[]);
        pass.draw(
            0..4,
            sprite_instances.first_instance + range.start
                ..sprite_instances.first_instance + range.end,
        );
        Ok(())
    }

    unsafe fn instance_bytes<T>(instances: &[T]) -> &[u8] {
        unsafe {
            std::slice::from_raw_parts(
                instances.as_ptr() as *const u8,
                std::mem::size_of_val(instances),
            )
        }
    }

    /// The alignment of an allocation of `byte_len` bytes of `stride`-sized
    /// records, and the bytes it takes up from that aligned offset.
    fn instance_allocation_layout(&self, stride: u64, byte_len: u64) -> (u64, u64) {
        // wgpu rejects zero-sized bindings, so empty primitive arrays still
        // reserve the 16-byte minimum.
        let size = byte_len.max(16);
        if self.uses_texture_instance_data {
            // The texture transport has no binding offset: the shader indexes
            // the instance texture absolutely, so each allocation must start on
            // a whole instance (a stride multiple) and a whole texel, and must
            // end on a texel boundary so the zero padding of its final partial
            // texel cannot overlap the next allocation.
            (
                least_common_multiple(self.instance_data_alignment, stride),
                size.next_multiple_of(INSTANCE_TEXTURE_TEXEL_SIZE),
            )
        } else {
            (self.instance_data_alignment.max(1), size)
        }
    }

    /// The most space `instances` can take up, including alignment padding.
    fn instance_allocation_bound<T>(&self, instances: &[T]) -> u64 {
        let stride = (std::mem::size_of::<T>() as u64).max(1);
        let (alignment, allocation_size) =
            self.instance_allocation_layout(stride, std::mem::size_of_val(instances) as u64);
        alignment + allocation_size
    }

    /// Grows the instance data up front if `size` more bytes won't fit, so the
    /// allocations that follow land in the same buffer or texture.
    fn reserve_instance_data(&mut self, instance_offset: &mut u64, size: u64) -> Result<()> {
        if *instance_offset + size > self.instance_data_capacity {
            self.grow_instance_data(size)?;
            *instance_offset = 0;
        }
        Ok(())
    }

    fn write_instance_data<T>(
        &mut self,
        instance_offset: &mut u64,
        instances: &[T],
    ) -> Result<InstanceAllocation> {
        let data = unsafe { Self::instance_bytes(instances) };
        let stride = (std::mem::size_of::<T>() as u64).max(1);
        let (alignment, allocation_size) =
            self.instance_allocation_layout(stride, data.len() as u64);
        let mut offset = (*instance_offset).next_multiple_of(alignment);
        if offset + allocation_size > self.instance_data_capacity {
            self.grow_instance_data(allocation_size)?;
            offset = 0;
        }
        *instance_offset = offset + allocation_size;

        let first_instance = if self.uses_texture_instance_data {
            u32::try_from(offset / stride).context("instance index exceeds u32 range")?
        } else {
            0
        };

        let resources = self.resources();
        if !data.is_empty() {
            match &resources.instance_data {
                InstanceData::Storage(buffer) => resources.queue.write_buffer(buffer, offset, data),
                InstanceData::Texture { .. } => {
                    Self::write_instance_texture(resources, offset, data)
                }
            }
        }
        Ok(InstanceAllocation {
            offset,
            size: (data.len() as u64).max(16),
            first_instance,
        })
    }

    fn instance_binding_resource(
        &self,
        allocation: &InstanceAllocation,
    ) -> wgpu::BindingResource<'_> {
        match &self.resources().instance_data {
            InstanceData::Storage(buffer) => wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer,
                offset: allocation.offset,
                size: NonZeroU64::new(allocation.size),
            }),
            InstanceData::Texture { view, .. } => wgpu::BindingResource::TextureView(view),
        }
    }

    fn write_instance_binding<T>(
        &mut self,
        label: &str,
        instance_offset: &mut u64,
        instances: &[T],
    ) -> Result<InstanceBinding> {
        if instances.is_empty() {
            return Ok(InstanceBinding::default());
        }
        let allocation = self.write_instance_data(instance_offset, instances)?;
        let resources = self.resources();
        let bind_group = resources
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &resources.bind_group_layouts.instances,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.instance_binding_resource(&allocation),
                }],
            });
        Ok(InstanceBinding {
            bind_group: Some(bind_group),
            first_instance: allocation.first_instance,
        })
    }

    fn write_path_tiles(
        &mut self,
        scene: &Scene,
        instance_offset: &mut u64,
    ) -> Result<PathTileBinding> {
        if scene.paths.is_empty() {
            return Ok(PathTileBinding::default());
        }
        let mut paint_data = Vec::with_capacity(scene.paths.len());
        let mut curve_data = Vec::new();
        let mut tile_data = Vec::new();
        for path in &scene.paths {
            path.append_to(&mut paint_data, &mut curve_data, &mut tile_data);
        }

        // All three arrays are bound together, so they must not be split by a
        // grow partway through.
        let reserved = self.instance_allocation_bound(&paint_data)
            + self.instance_allocation_bound(&curve_data)
            + self.instance_allocation_bound(&tile_data);
        self.reserve_instance_data(instance_offset, reserved)?;

        let paints = self.write_instance_data(instance_offset, &paint_data)?;
        let curves = self.write_instance_data(instance_offset, &curve_data)?;
        let tiles = self.write_instance_data(instance_offset, &tile_data)?;

        let resources = self.resources();
        let bind_group = if self.uses_texture_instance_data {
            resources
                .device
                .create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("path_tiles_bind_group"),
                    layout: &resources.bind_group_layouts.path_tiles,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.instance_binding_resource(&tiles),
                    }],
                })
        } else {
            resources
                .device
                .create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("path_tiles_bind_group"),
                    layout: &resources.bind_group_layouts.path_tiles,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.instance_binding_resource(&tiles),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: self.instance_binding_resource(&curves),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: self.instance_binding_resource(&paints),
                        },
                    ],
                })
        };
        Ok(PathTileBinding {
            tiles: InstanceBinding {
                bind_group: Some(bind_group),
                first_instance: tiles.first_instance,
            },
            paint_base: paints.first_instance,
            curve_base: curves.first_instance,
        })
    }

    fn write_instance_texture(resources: &WgpuResources, offset: u64, data: &[u8]) {
        let InstanceData::Texture {
            texture,
            width,
            height,
            ..
        } = &resources.instance_data
        else {
            return;
        };
        let mut byte_offset = 0usize;
        let mut texel_offset = offset / INSTANCE_TEXTURE_TEXEL_SIZE;
        while byte_offset < data.len() {
            let x = (texel_offset % u64::from(*width)) as u32;
            let y = (texel_offset / u64::from(*width)) as u32;
            if y >= *height {
                // The capacity check in write_instance_binding should make this
                // unreachable. Truncating silently would leave stale bytes in the
                // texture and draw garbage for the remaining instances.
                debug_assert!(
                    false,
                    "instance texture write out of bounds: row {y} >= height {}",
                    *height
                );
                log::error!(
                    "instance texture write out of bounds; dropping {} bytes of instance data",
                    data.len() - byte_offset
                );
                return;
            }
            let available_texels = u64::from(*width - x);
            let remaining_bytes = data.len() - byte_offset;
            let complete_texels = remaining_bytes as u64 / INSTANCE_TEXTURE_TEXEL_SIZE;
            let texels = complete_texels.min(available_texels);
            if texels > 0 {
                let byte_count = (texels * INSTANCE_TEXTURE_TEXEL_SIZE) as usize;
                resources.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x, y, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &data[byte_offset..byte_offset + byte_count],
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(byte_count as u32),
                        rows_per_image: None,
                    },
                    wgpu::Extent3d {
                        width: texels as u32,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                );
                byte_offset += byte_count;
                texel_offset += texels;
                continue;
            }

            let mut final_texel = [0; INSTANCE_TEXTURE_TEXEL_SIZE as usize];
            final_texel[..remaining_bytes].copy_from_slice(&data[byte_offset..]);
            resources.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &final_texel,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(INSTANCE_TEXTURE_TEXEL_SIZE as u32),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            break;
        }
    }

    fn grow_instance_data(&mut self, required: u64) -> Result<()> {
        let capacity = (self.instance_data_capacity * 2)
            .max(required.next_power_of_two())
            .min(self.max_instance_data_size);
        anyhow::ensure!(
            capacity >= required,
            "instance data needs {required} bytes, above the maximum of {}",
            self.max_instance_data_size
        );
        anyhow::ensure!(
            capacity > self.instance_data_capacity,
            "frame instance data exceeds the {}-byte maximum",
            self.max_instance_data_size
        );
        log::debug!(
            "instance data grown from {} to {capacity}",
            self.instance_data_capacity
        );
        // Bind groups created earlier in the frame keep the previous buffer or
        // texture alive, so allocations written before the grow remain valid;
        // only subsequent writes land in the new allocation.
        let uses_texture_instance_data = self.uses_texture_instance_data;
        let resources = self.resources_mut();
        if uses_texture_instance_data {
            let max_texture_dimension = resources.device.limits().max_texture_dimension_2d;
            let (instance_data, actual_capacity) =
                Self::create_instance_texture(&resources.device, capacity, max_texture_dimension);
            resources.instance_data = instance_data;
            self.instance_data_capacity = actual_capacity;
        } else {
            resources.instance_data =
                InstanceData::Storage(resources.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("instance_buffer"),
                    size: capacity,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
            self.instance_data_capacity = capacity;
        }
        Ok(())
    }
}

impl WgpuRenderer {
    /// Mark the surface as unconfigured so rendering is skipped until a new
    /// surface is provided via [`replace_surface`](Self::replace_surface).
    ///
    /// This does **not** drop the renderer — the device, queue, atlas, and
    /// pipelines stay alive.  Use this when the native window is destroyed
    /// (e.g. Android `TerminateWindow`) but you intend to re-create the
    /// surface later without losing cached atlas textures.
    pub fn unconfigure_surface(&mut self) {
        self.state = match std::mem::replace(&mut self.state, RendererState::Released) {
            RendererState::Ready { core, surface } => {
                drop(surface);
                RendererState::Unconfigured { core }
            }
            state @ (RendererState::Unconfigured { .. } | RendererState::Released) => state,
        };
    }

    /// Replace the wgpu surface with a new one (e.g. after Android destroys
    /// and recreates the native window).  Keeps the device, queue, atlas, and
    /// all pipelines intact so cached `AtlasTextureId`s remain valid.
    ///
    /// The `instance` **must** be the same [`wgpu::Instance`] that was used to
    /// create the adapter and device (i.e. from the [`WgpuContext`]).  Using a
    /// different instance will cause a "Device does not exist" panic because
    /// the wgpu device is bound to its originating instance.
    #[cfg(not(target_family = "wasm"))]
    pub fn replace_surface<W: HasWindowHandle>(
        &mut self,
        window: &W,
        config: WgpuSurfaceConfig,
        instance: &wgpu::Instance,
    ) -> anyhow::Result<()> {
        let window_handle = window
            .window_handle()
            .map_err(|e| anyhow::anyhow!("Failed to get window handle: {e}"))?;

        let surface = create_surface(instance, window_handle.as_raw())?;

        let width = (config.size.width.0 as u32).max(1);
        let height = (config.size.height.0 as u32).max(1);

        let alpha_mode = if config.transparent {
            self.transparent_alpha_mode
        } else {
            self.opaque_alpha_mode
        };
        let alpha_mode_changed = alpha_mode != self.surface_config.alpha_mode;

        self.surface_config.width = width;
        self.surface_config.height = height;
        self.surface_config.alpha_mode = alpha_mode;
        if let Some(mode) = config.preferred_present_mode {
            self.surface_config.present_mode = mode;
        }

        let mut core = match std::mem::replace(&mut self.state, RendererState::Released) {
            RendererState::Ready {
                core,
                surface: old_surface,
            } => {
                drop(old_surface);
                core
            }
            RendererState::Unconfigured { core } => core,
            RendererState::Released => {
                anyhow::bail!("Cannot replace the surface: GPU resources have been released")
            }
        };
        if alpha_mode_changed {
            core.rebuild_pipelines(SurfaceFormats::of(&self.surface_config).view, alpha_mode);
        }
        surface.configure(&core.resources.device, &self.surface_config);
        self.state = RendererState::Ready { surface, core };

        Ok(())
    }

    pub fn destroy(&mut self) {
        // Release surface-bound GPU resources eagerly so the underlying native
        // window can be destroyed before the renderer itself is dropped.
        self.state = RendererState::Released;
    }

    /// Returns true if the GPU device was lost and recovery is needed.
    pub fn device_lost(&self) -> bool {
        self.device_errors.device_lost()
    }

    /// Returns true if a redraw is needed because GPU state was cleared.
    /// Calling this method clears the flag.
    pub fn needs_redraw(&mut self) -> bool {
        std::mem::take(&mut self.needs_redraw)
    }

    /// Recovers from a lost GPU device by recreating the renderer with a new context.
    ///
    /// Call this after detecting `device_lost()` returns true.
    ///
    /// This method coordinates recovery across multiple windows:
    /// - The first window to call this will recreate the shared context
    /// - Subsequent windows will adopt the already-recovered context
    #[cfg(not(target_family = "wasm"))]
    pub fn recover<W>(&mut self, window: &W) -> anyhow::Result<()>
    where
        W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
    {
        let gpu_context = self.context.as_ref().expect("recover requires gpu_context");

        // Check if another window already recovered the context
        let needs_new_context = gpu_context
            .borrow()
            .as_ref()
            .is_none_or(|ctx| ctx.device_lost());

        let window_handle = window
            .window_handle()
            .map_err(|e| anyhow::anyhow!("Failed to get window handle: {e}"))?;

        let config = WgpuSurfaceConfig {
            size: gpui::Size {
                width: gpui::DevicePixels(self.surface_config.width as i32),
                height: gpui::DevicePixels(self.surface_config.height as i32),
            },
            transparent: self.surface_config.alpha_mode != wgpu::CompositeAlphaMode::Opaque,
            preferred_present_mode: Some(self.surface_config.present_mode),
        };

        let surface = if needs_new_context {
            log::warn!("GPU device lost, recreating context...");

            // Drop old resources to release Arc<Device>/Arc<Queue> and GPU resources
            self.state = RendererState::Released;
            *gpu_context.borrow_mut() = None;

            // Wait briefly for the GPU driver to stabilize, then try to
            // recreate the context without software renderers. If this fails
            // the caller should request another frame and retry — the real GPU
            // may need more time to come back (e.g. after suspend/resume).
            std::thread::sleep(std::time::Duration::from_millis(350));

            let (surface, new_context) = WgpuContext::new_with_surface(
                window,
                |instance| create_surface(instance, window_handle.as_raw()),
                &config,
                self.compositor_gpu,
                true,
            )?;
            *gpu_context.borrow_mut() = Some(new_context);
            surface
        } else {
            let ctx_ref = gpu_context.borrow();
            let instance = &ctx_ref.as_ref().unwrap().instance;
            create_surface(instance, window_handle.as_raw())?
        };

        let gpu_context = Rc::clone(gpu_context);
        let ctx_ref = gpu_context.borrow();
        let context = ctx_ref.as_ref().expect("context should exist");

        self.state = RendererState::Released;
        self.atlas.handle_device_lost(context);

        let is_bgr = self.is_bgr;
        *self = Self::new_internal(
            Some(gpu_context.clone()),
            context,
            surface,
            config,
            needs_new_context,
            self.compositor_gpu,
            self.atlas.clone(),
        )?;
        self.set_subpixel_layout(is_bgr);

        log::info!("GPU recovery complete");
        Ok(())
    }
}

#[cfg(all(not(target_family = "wasm"), any(test, feature = "headless-renderer")))]
struct HeadlessRenderTarget {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

#[cfg(all(not(target_family = "wasm"), any(test, feature = "headless-renderer")))]
impl HeadlessRenderTarget {
    fn size(&self) -> Size<DevicePixels> {
        Size {
            width: DevicePixels(self.texture.width() as i32),
            height: DevicePixels(self.texture.height() as i32),
        }
    }
}

#[cfg(all(not(target_family = "wasm"), any(test, feature = "headless-renderer")))]
struct HeadlessReadbackBuffer {
    buffer: wgpu::Buffer,
    width: u32,
    height: u32,
    /// yuv420p planes instead of BGRA rows.
    yuv420p: bool,
    padded_bytes_per_row: u32,
}

/// Converts the render target to yuv420p in a compute pass.
#[cfg(all(not(target_family = "wasm"), any(test, feature = "headless-renderer")))]
struct Yuv420pPacker {
    pipeline: wgpu::ComputePipeline,
    planes: wgpu::Buffer,
    /// The render target and `planes`.
    bindings: wgpu::BindGroup,
    target: wgpu::Texture,
}

#[cfg(all(not(target_family = "wasm"), any(test, feature = "headless-renderer")))]
impl Yuv420pPacker {
    fn new(device: &wgpu::Device, target: &HeadlessRenderTarget) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shader_yuv420p.wgsl"));
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("yuv420p"),
            layout: None,
            module: &shader,
            entry_point: Some("pack"),
            compilation_options: Default::default(),
            cache: None,
        });
        let planes = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("yuv420p_planes"),
            size: u64::from(target.texture.width()) * u64::from(target.texture.height()) * 3 / 2,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("yuv420p"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&target.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: planes.as_entire_binding(),
                },
            ],
        });
        Self {
            pipeline,
            planes,
            bindings,
            target: target.texture.clone(),
        }
    }

    /// Converts the target and copies its planes to `readback`.
    fn pack(&self, encoder: &mut wgpu::CommandEncoder, readback: &wgpu::Buffer) {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bindings, &[]);
        // 8x8 invocations of 8x2 pixels each.
        let (width, height) = (self.target.width(), self.target.height());
        pass.dispatch_workgroups(width.div_ceil(64), height.div_ceil(16), 1);
        drop(pass);
        encoder.copy_buffer_to_buffer(&self.planes, 0, readback, 0, self.planes.size());
    }
}

/// A frame copied into `readback_buffers[slot]` whose mapping hasn't been read yet.
#[cfg(all(not(target_family = "wasm"), any(test, feature = "headless-renderer")))]
struct PendingReadback {
    slot: usize,
    submission: wgpu::SubmissionIndex,
    mapped: std::sync::mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
}

#[cfg(all(not(target_family = "wasm"), any(test, feature = "headless-renderer")))]
pub struct WgpuHeadlessRenderer {
    context: WgpuContext,
    core: WgpuRendererCore,
    render_target: Option<HeadlessRenderTarget>,
    /// Two buffers, so one frame can be read back while the GPU renders the next.
    readback_buffers: [Option<HeadlessReadbackBuffer>; 2],
    /// Submitted frames, oldest first; at most one per buffer.
    pending_readbacks: std::collections::VecDeque<PendingReadback>,
    /// What each frame starts from: opaque black, or transparent with `with_transparent_background`.
    background: wgpu::Color,
    /// While set, submitted frames are read back as yuv420p; see `with_yuv420p_readback`.
    reads_yuv420p: std::rc::Rc<std::cell::Cell<bool>>,
    yuv420p: Option<Yuv420pPacker>,
    observed_error_generation: u64,
    /// `None` when the device supports neither timestamp nor pipeline statistics queries.
    #[cfg(feature = "bench-support")]
    gpu_frame_profiler: Option<GpuFrameProfiler>,
}

/// Measures frames submitted by `render_scene` with GPU queries: a start and end
/// timestamp and the vertex and fragment shader invocations of each render pass,
/// summed per frame.
///
/// Query sets are added as frames are submitted, so rendering never waits on the
/// GPU; all pending queries are resolved and read back when stats are taken.
#[cfg(all(not(target_family = "wasm"), feature = "bench-support"))]
struct GpuFrameProfiler {
    device: wgpu::Device,
    nanoseconds_per_tick: f64,
    /// `None` when the device doesn't support timestamp queries.
    timestamps: Option<QueryPool>,
    /// `None` when the device doesn't support pipeline statistics queries.
    pass_statistics: Option<QueryPool>,
    /// How many render passes each pending frame recorded.
    passes_per_frame: Vec<u32>,
}

#[cfg(all(not(target_family = "wasm"), feature = "bench-support"))]
impl GpuFrameProfiler {
    /// Results are written in flag declaration order: vertex, then fragment.
    const PASS_STATISTICS: wgpu::PipelineStatisticsTypes =
        wgpu::PipelineStatisticsTypes::VERTEX_SHADER_INVOCATIONS
            .union(wgpu::PipelineStatisticsTypes::FRAGMENT_SHADER_INVOCATIONS);

    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        let features = device.features();
        let nanoseconds_per_tick = f64::from(queue.get_timestamp_period());
        let timestamps = (features.contains(wgpu::Features::TIMESTAMP_QUERY)
            && nanoseconds_per_tick > 0.0
            && nanoseconds_per_tick.is_finite())
        .then(|| QueryPool::new(wgpu::QueryType::Timestamp));
        let pass_statistics = features
            .contains(wgpu::Features::PIPELINE_STATISTICS_QUERY)
            .then(|| QueryPool::new(wgpu::QueryType::PipelineStatistics(Self::PASS_STATISTICS)));
        if timestamps.is_none() && pass_statistics.is_none() {
            return None;
        }
        Some(Self {
            device: device.clone(),
            nanoseconds_per_tick,
            timestamps,
            pass_statistics,
            passes_per_frame: Vec::new(),
        })
    }

    fn take_stats(&mut self, queue: &wgpu::Queue) -> anyhow::Result<gpui::GpuStats> {
        let mut stats = gpui::GpuStats::default();
        let passes_per_frame = std::mem::take(&mut self.passes_per_frame);
        if let Some(timestamps) = &mut self.timestamps {
            let values = timestamps.read(&self.device, queue)?;
            let mut passes = values.chunks_exact(2);
            for pass_count in &passes_per_frame {
                let ticks: u64 = passes
                    .by_ref()
                    .take(*pass_count as usize)
                    .map(|pass| pass[1].saturating_sub(pass[0]))
                    .sum();
                stats.frame_times.push(std::time::Duration::from_nanos(
                    (ticks as f64 * self.nanoseconds_per_tick) as u64,
                ));
            }
        }
        if let Some(pass_statistics) = &mut self.pass_statistics {
            let values = pass_statistics.read(&self.device, queue)?;
            let mut passes = values.chunks_exact(2);
            for pass_count in &passes_per_frame {
                let (vertex, fragment) = passes
                    .by_ref()
                    .take(*pass_count as usize)
                    .fold((0, 0), |(vertex, fragment), pass| {
                        (vertex + pass[0], fragment + pass[1])
                    });
                stats.vertex_shader_invocations.push(vertex);
                stats.fragment_shader_invocations.push(fragment);
            }
        }
        Ok(stats)
    }
}

#[cfg(all(not(target_family = "wasm"), feature = "bench-support"))]
impl FrameQueries for GpuFrameProfiler {
    fn timestamp_writes(&mut self) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        if let Some(passes) = self.passes_per_frame.last_mut() {
            *passes += 1;
        }
        let timestamps = self.timestamps.as_mut()?;
        let (query_set, start_index) = timestamps.reserve(&self.device, 2);
        Some(wgpu::RenderPassTimestampWrites {
            query_set,
            beginning_of_pass_write_index: Some(start_index),
            end_of_pass_write_index: Some(start_index + 1),
        })
    }

    fn pass_began(&mut self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(pass_statistics) = &mut self.pass_statistics {
            let (query_set, query_index) = pass_statistics.reserve(&self.device, 1);
            pass.begin_pipeline_statistics_query(query_set, query_index);
        }
    }

    fn pass_ending(&mut self, pass: &mut wgpu::RenderPass<'_>) {
        if self.pass_statistics.is_some() {
            pass.end_pipeline_statistics_query();
        }
    }
}

/// Query sets of one type, filled in order and read back all at once.
#[cfg(all(not(target_family = "wasm"), feature = "bench-support"))]
struct QueryPool {
    ty: wgpu::QueryType,
    sets: Vec<wgpu::QuerySet>,
    reserved: u32,
}

#[cfg(all(not(target_family = "wasm"), feature = "bench-support"))]
impl QueryPool {
    const QUERIES_PER_SET: u32 = wgpu::QUERY_SET_MAX_QUERIES;

    fn new(ty: wgpu::QueryType) -> Self {
        Self {
            ty,
            sets: Vec::new(),
            reserved: 0,
        }
    }

    /// Reserves `count` consecutive queries in one query set, returning the set and
    /// the first query's index. `count` must divide `QUERIES_PER_SET`.
    fn reserve(&mut self, device: &wgpu::Device, count: u32) -> (&wgpu::QuerySet, u32) {
        debug_assert_eq!(Self::QUERIES_PER_SET % count, 0);
        let set_index = (self.reserved / Self::QUERIES_PER_SET) as usize;
        if set_index == self.sets.len() {
            self.sets
                .push(device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: Some("gpu_frame_profiler_queries"),
                    ty: self.ty,
                    count: Self::QUERIES_PER_SET,
                }));
        }
        let query_index = self.reserved % Self::QUERIES_PER_SET;
        self.reserved += count;
        (&self.sets[set_index], query_index)
    }

    /// Waits for every query reserved since the last call and returns their
    /// values in reservation order.
    fn read(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> anyhow::Result<Vec<u64>> {
        let reserved = std::mem::take(&mut self.reserved);
        if reserved == 0 {
            return Ok(Vec::new());
        }
        let values_per_query = match self.ty {
            wgpu::QueryType::PipelineStatistics(types) => types.bits().count_ones(),
            _ => 1,
        };
        let bytes_per_query = u64::from(values_per_query) * std::mem::size_of::<u64>() as u64;
        let size = u64::from(reserved) * bytes_per_query;
        let resolve_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gpu_frame_profiler_resolve"),
            size,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gpu_frame_profiler_readback"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("gpu_frame_profiler_encoder"),
        });
        let mut remaining = reserved;
        for (index, query_set) in self.sets.iter().enumerate() {
            if remaining == 0 {
                break;
            }
            let queries = remaining.min(Self::QUERIES_PER_SET);
            let offset = index as u64 * u64::from(Self::QUERIES_PER_SET) * bytes_per_query;
            encoder.resolve_query_set(query_set, 0..queries, &resolve_buffer, offset);
            remaining -= queries;
        }
        encoder.copy_buffer_to_buffer(&resolve_buffer, 0, &readback_buffer, 0, size);
        let submission = queue
            .submit(std::iter::once(encoder.finish()))
            .context("GPU frame query submission did not start")?;
        let (sender, receiver) = std::sync::mpsc::channel();
        readback_buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                sender.send(result).ok();
            });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .context("waiting for GPU frame queries")?;
        receiver
            .recv_timeout(std::time::Duration::from_secs(30))
            .context("receiving GPU frame queries")?
            .context("mapping GPU frame queries")?;
        let mapped = readback_buffer.slice(..).get_mapped_range()?;
        Ok(bytemuck::cast_slice(&mapped).to_vec())
    }
}

#[cfg(all(not(target_family = "wasm"), any(test, feature = "headless-renderer")))]
impl WgpuHeadlessRenderer {
    /// Opens the GPU on another thread, so a renderer made later finds it open.
    pub fn open_gpu_early() {
        // A failure is reported when the renderer is made: that tries again.
        thread::spawn(WgpuContext::new_headless);
    }

    pub fn new() -> anyhow::Result<Self> {
        let (context, target_format) = WgpuContext::new_headless()?;
        // The device may be shared with earlier renderers; observe only errors raised from
        // here on, including any while this renderer builds its pipelines.
        let observed_error_generation = context.errors().current_generation();
        #[cfg(feature = "bench-support")]
        let gpu_frame_profiler = GpuFrameProfiler::new(&context.device, &context.queue);
        let atlas = Arc::new(WgpuAtlas::from_context(&context));
        let core = WgpuRendererCore::new(
            &context,
            atlas,
            target_format,
            wgpu::CompositeAlphaMode::Opaque,
        );

        Ok(Self {
            context,
            core,
            render_target: None,
            readback_buffers: [None, None],
            pending_readbacks: std::collections::VecDeque::new(),
            background: wgpu::Color::BLACK,
            reads_yuv420p: Default::default(),
            yuv420p: None,
            observed_error_generation,
            #[cfg(feature = "bench-support")]
            gpu_frame_profiler,
        })
    }

    /// Starts each frame from transparent instead of opaque black, so what isn't painted reads
    /// back with zero alpha. Pixels read back are then premultiplied.
    pub fn with_transparent_background(mut self) -> Self {
        self.background = wgpu::Color::TRANSPARENT;
        self
    }

    /// While `when` is set, submitted frames are read back as BT.709 limited-range yuv420p
    /// instead of BGRA: the three planes in a row, unpadded, for frames `can_pack_yuv420p`
    /// allows. The GPU converts them, and there's less than half as much to read.
    pub fn with_yuv420p_readback(mut self, when: std::rc::Rc<std::cell::Cell<bool>>) -> Self {
        self.reads_yuv420p = when;
        self
    }

    /// Whether the GPU can convert frames this size: it needs compute shaders, whole words of
    /// chroma in each row, and an even height.
    pub fn can_pack_yuv420p(&self, width: u32, height: u32) -> bool {
        let limits = self.core.resources().device.limits();
        limits.max_compute_workgroups_per_dimension > 0
            && width.is_multiple_of(8)
            && height.is_multiple_of(2)
            && u64::from(width) * u64::from(height) * 3 / 2 <= limits.max_storage_buffer_binding_size
    }

    /// The GPU adapter this renderer draws with: its name, backend, device type and driver.
    pub fn adapter_info(&self) -> wgpu::AdapterInfo {
        self.context.adapter.get_info()
    }

    fn ensure_readback_buffer(
        &mut self,
        slot: usize,
        width: u32,
        height: u32,
        yuv420p: bool,
    ) -> anyhow::Result<()> {
        if self.readback_buffers[slot]
            .as_ref()
            .is_some_and(|rb| (rb.width, rb.height, rb.yuv420p) == (width, height, yuv420p))
        {
            return Ok(());
        }
        let bytes_per_row = width
            .checked_mul(4)
            .ok_or_else(|| anyhow::anyhow!("Headless render target row size overflowed"))?;
        let padded_bytes_per_row = if yuv420p {
            width
        } else {
            bytes_per_row
                .checked_next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
                .ok_or_else(|| anyhow::anyhow!("Headless padded row size overflowed"))?
        };
        let buffer_size = u64::from(padded_bytes_per_row)
            .checked_mul(u64::from(height))
            .map(|size| if yuv420p { size * 3 / 2 } else { size })
            .ok_or_else(|| anyhow::anyhow!("Headless readback buffer size overflowed"))?;
        anyhow::ensure!(
            buffer_size <= self.core.resources.device.limits().max_buffer_size,
            "Headless readback buffer size {buffer_size} exceeds maximum buffer size {}",
            self.core.resources.device.limits().max_buffer_size
        );
        let buffer = self
            .core
            .resources
            .device
            .create_buffer(&wgpu::BufferDescriptor {
                label: Some("headless_readback_buffer"),
                size: buffer_size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
        self.readback_buffers[slot] = Some(HeadlessReadbackBuffer {
            buffer,
            width,
            height,
            yuv420p,
            padded_bytes_per_row,
        });
        Ok(())
    }

    fn ensure_render_target(&mut self, size: Size<DevicePixels>) -> anyhow::Result<()> {
        anyhow::ensure!(
            size.width.0 > 0 && size.height.0 > 0,
            "invalid headless render target size: {size:?}"
        );
        anyhow::ensure!(
            size.width.0 as u32 <= self.core.max_texture_size
                && size.height.0 as u32 <= self.core.max_texture_size,
            "headless render target size {size:?} exceeds maximum texture dimension {}",
            self.core.max_texture_size
        );
        if self
            .render_target
            .as_ref()
            .is_some_and(|target| target.size() == size)
        {
            return Ok(());
        }

        let texture = self
            .core
            .resources
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("headless_render_target"),
                size: wgpu::Extent3d {
                    width: size.width.0 as u32,
                    height: size.height.0 as u32,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.core.target_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.render_target = Some(HeadlessRenderTarget { texture, view });
        Ok(())
    }

    fn check_gpu_errors(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.context.device_lost(),
            "GPU device was lost during headless rendering"
        );
        if let Some(error) = self
            .context
            .errors()
            .observe_error(&mut self.observed_error_generation)
        {
            anyhow::bail!("GPU error during headless rendering: {error}");
        }
        Ok(())
    }

    fn render(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
        time_on_gpu: bool,
    ) -> anyhow::Result<()> {
        self.check_gpu_errors()?;
        self.ensure_render_target(size)?;
        let (texture, view) = {
            let target = self
                .render_target
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Headless render target was not created"))?;
            (target.texture.clone(), target.view.clone())
        };
        #[cfg(feature = "bench-support")]
        let recorded_frame = self.gpu_frame_profiler.is_some() && time_on_gpu;
        #[cfg(feature = "bench-support")]
        let queries = self
            .gpu_frame_profiler
            .as_mut()
            .filter(|_| time_on_gpu)
            .map(|profiler| {
                profiler.passes_per_frame.push(0);
                profiler as &mut (dyn FrameQueries + 'static)
            });
        #[cfg(not(feature = "bench-support"))]
        let queries = {
            _ = time_on_gpu;
            None
        };
        let result = self
            .core
            .render_frame(scene, &texture, &view, size, self.background, queries);
        #[cfg(feature = "bench-support")]
        if result.is_err() && recorded_frame {
            if let Some(profiler) = &mut self.gpu_frame_profiler {
                profiler.passes_per_frame.pop();
            }
        }
        result?;
        Ok(())
    }

    /// Renders `scene`, waits for it, and passes the mapped readback buffer to `callback`.
    fn render_and_read_with(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
        callback: &mut dyn FnMut(&[u8], u32, u32, u32, bool) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.pending_readbacks.is_empty(),
            "read submitted frames before rendering synchronously"
        );
        self.submit_and_read_later(scene, size)?;
        self.read_submitted_with(callback)
    }

    /// Renders `scene` and copies the render target into a free readback buffer in one
    /// submission, then starts mapping it without waiting.
    fn submit_and_read_later(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> anyhow::Result<()> {
        let slot = (0..2)
            .find(|slot| self.pending_readbacks.iter().all(|p| p.slot != *slot))
            .ok_or_else(|| anyhow::anyhow!("read a submitted frame before submitting another"))?;
        self.check_gpu_errors()?;
        self.ensure_render_target(size)?;
        let (width, height, texture, view) = {
            let target = self
                .render_target
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Headless render target was not created"))?;
            (
                target.texture.width(),
                target.texture.height(),
                target.texture.clone(),
                target.view.clone(),
            )
        };
        let yuv420p = self.reads_yuv420p.get();
        self.ensure_readback_buffer(slot, width, height, yuv420p)?;
        if yuv420p && self.yuv420p.as_ref().is_none_or(|y| y.target != texture) {
            let target = self.render_target.as_ref();
            self.yuv420p = target.map(|t| Yuv420pPacker::new(&self.core.resources().device, t));
        }

        let mut encoder =
            self.core
                .render_frame_encoder(scene, &texture, &view, size, self.background, None)?;

        let readback = self.readback_buffers[slot]
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Headless readback buffer was not created"))?;
        if let Some(packer) = self.yuv420p.as_ref().filter(|_| yuv420p) {
            packer.pack(&mut encoder, &readback.buffer);
        } else {
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback.buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(readback.padded_bytes_per_row),
                        rows_per_image: Some(height),
                    },
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
        let submission = self
            .core
            .resources
            .queue
            .submit(std::iter::once(encoder.finish()))
            .context("headless readback submission did not start")?;
        let (sender, mapped) = std::sync::mpsc::channel();
        readback
            .buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                if sender.send(result).is_err() {
                    log::error!("Headless readback receiver was dropped before mapping completed");
                }
            });
        self.pending_readbacks.push_back(PendingReadback {
            slot,
            submission,
            mapped,
        });
        Ok(())
    }

    /// Waits for the oldest submitted frame and passes its mapped readback buffer to `callback`.
    fn read_submitted_with(
        &mut self,
        callback: &mut dyn FnMut(&[u8], u32, u32, u32, bool) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let pending = self
            .pending_readbacks
            .pop_front()
            .ok_or_else(|| anyhow::anyhow!("no submitted frame to read"))?;
        self.core
            .resources
            .device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(pending.submission),
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .map_err(|error| anyhow::anyhow!("Failed to wait for headless rendering: {error}"))?;
        pending
            .mapped
            .recv_timeout(std::time::Duration::from_secs(30))
            .map_err(|error| anyhow::anyhow!("Failed to receive headless mapping result: {error}"))?
            .map_err(|error| anyhow::anyhow!("Failed to map headless readback buffer: {error}"))?;

        let is_rgba = self.core.target_format == wgpu::TextureFormat::Rgba8Unorm;
        let gpu_error = self.check_gpu_errors();
        let readback = self.readback_buffers[pending.slot]
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Headless readback buffer was not created"))?;
        let result = gpu_error.and_then(|()| {
            let mapped_data = readback.buffer.slice(..).get_mapped_range()?;
            callback(
                &mapped_data,
                readback.width,
                readback.height,
                readback.padded_bytes_per_row,
                is_rgba,
            )
        });
        readback.buffer.unmap();
        result
    }
}

#[cfg(all(not(target_family = "wasm"), any(test, feature = "headless-renderer")))]
impl gpui::PlatformHeadlessRenderer for WgpuHeadlessRenderer {
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> anyhow::Result<gpui::BgraImage> {
        let mut out = None;
        self.render_and_read_with(
            scene,
            size,
            &mut |mapped_data, width, height, padded_bytes_per_row, is_rgba| {
                let bytes_per_row = width
                    .checked_mul(4)
                    .ok_or_else(|| anyhow::anyhow!("Headless render target row size overflowed"))?;
                let pixel_capacity = usize::try_from(u64::from(bytes_per_row) * u64::from(height))
                    .map_err(|_| {
                        anyhow::anyhow!("Headless image size exceeds addressable memory")
                    })?;
                let mut pixels = Vec::with_capacity(pixel_capacity);
                if padded_bytes_per_row == bytes_per_row {
                    pixels.extend_from_slice(&mapped_data[..pixel_capacity]);
                } else {
                    for row in mapped_data
                        .chunks_exact(padded_bytes_per_row as usize)
                        .take(height as usize)
                    {
                        pixels.extend_from_slice(&row[..bytes_per_row as usize]);
                    }
                }
                if is_rgba {
                    for pixel in pixels.chunks_exact_mut(4) {
                        pixel.swap(0, 2);
                    }
                }
                out = Some(gpui::BgraImage::from_bgra(width, height, pixels)?);
                Ok(())
            },
        )?;
        out.ok_or_else(|| anyhow::anyhow!("Headless readback produced no image"))
    }

    fn render_scene_with(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
        callback: &mut dyn FnMut(&[u8], u32, u32, u32, bool) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        self.render_and_read_with(scene, size, callback)
    }

    fn submit_scene_readback(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> anyhow::Result<()> {
        self.submit_and_read_later(scene, size)
    }

    fn read_submitted_scene(
        &mut self,
        callback: &mut dyn FnMut(&[u8], u32, u32, u32, bool) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        self.read_submitted_with(callback)
    }

    fn render_scene(&mut self, scene: &Scene, size: Size<DevicePixels>) -> anyhow::Result<()> {
        self.render(scene, size, true)
    }

    fn sprite_atlas(&self) -> Arc<dyn gpui::PlatformAtlas> {
        self.core.atlas.clone()
    }

    #[cfg(feature = "bench-support")]
    fn take_gpu_stats(&mut self) -> anyhow::Result<gpui::GpuStats> {
        let Some(profiler) = &mut self.gpu_frame_profiler else {
            return Err(gpui::GpuStatsUnsupported.into());
        };
        let stats = profiler.take_stats(&self.context.queue)?;
        self.check_gpu_errors()?;
        Ok(stats)
    }
}

/// GPU queries a benchmark records around each render pass of a frame.
trait FrameQueries {
    /// Called before each render pass begins, for the pass's timestamp writes.
    fn timestamp_writes(&mut self) -> Option<wgpu::RenderPassTimestampWrites<'_>>;

    /// Called right after each of the frame's render passes begins.
    fn pass_began(&mut self, pass: &mut wgpu::RenderPass<'_>);

    /// Called right before each of the frame's render passes ends.
    fn pass_ending(&mut self, pass: &mut wgpu::RenderPass<'_>);
}

fn instance_range(range: Range<usize>) -> Range<u32> {
    range.start as u32..range.end as u32
}

#[cfg(not(target_family = "wasm"))]
fn create_surface(
    instance: &wgpu::Instance,
    raw_window_handle: raw_window_handle::RawWindowHandle,
) -> anyhow::Result<wgpu::Surface<'static>> {
    unsafe {
        instance
            .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                // Fall back to the display handle already provided via InstanceDescriptor::display.
                raw_display_handle: None,
                raw_window_handle,
            })
            .map_err(|e| anyhow::anyhow!("Failed to create surface: {e}"))
    }
}

struct RenderingParameters {
    gamma_ratios: [f32; 4],
    grayscale_enhanced_contrast: f32,
    subpixel_enhanced_contrast: f32,
}

impl RenderingParameters {
    fn new() -> Self {
        use std::env;

        let gamma = env::var("GPUI_FONTS_GAMMA")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.8_f32)
            .clamp(1.0, 2.2);
        let gamma_ratios = get_gamma_correction_ratios(gamma);

        let grayscale_enhanced_contrast = env::var("GPUI_FONTS_GRAYSCALE_ENHANCED_CONTRAST")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.0_f32)
            .max(0.0);

        let subpixel_enhanced_contrast = env::var("GPUI_FONTS_SUBPIXEL_ENHANCED_CONTRAST")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.5_f32)
            .max(0.0);

        Self {
            gamma_ratios,
            grayscale_enhanced_contrast,
            subpixel_enhanced_contrast,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        BorderStyle, ColorSpace, ContentMask, Corners, Edges, Hsla, MonochromeSprite, PathCurve,
        PathPaint, PathTile, Point, PolychromeSprite, Quad, Shadow, Size, SubpixelSprite,
        TransformationMatrix, Underline, linear_color_stop, linear_gradient,
    };
    #[cfg(target_os = "linux")]
    use gpui::{DevicePixels, PlatformHeadlessRenderer, Scene};

    #[cfg(target_os = "linux")]
    fn device_size(width: i32, height: i32) -> Size<DevicePixels> {
        Size {
            width: DevicePixels(width),
            height: DevicePixels(height),
        }
    }

    #[cfg(target_os = "linux")]
    fn solid_quad(x: f32, y: f32, width: f32, height: f32, color: Hsla) -> Quad {
        let bounds = Bounds {
            origin: Point {
                x: x.into(),
                y: y.into(),
            },
            size: Size {
                width: width.into(),
                height: height.into(),
            },
        };
        Quad {
            order: 0,
            border_style: BorderStyle::Solid,
            bounds,
            content_mask: ContentMask { bounds },
            background: color.into(),
            border_color: color,
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
            ..Default::default()
        }
    }

    #[cfg(all(target_os = "linux", feature = "bench-support"))]
    #[test]
    fn headless_renderer_measures_each_rendered_frame_on_the_gpu() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let Some(profiler) = &renderer.gpu_frame_profiler else {
            assert!(renderer.take_gpu_stats().is_err());
            return Ok(());
        };
        let has_timestamps = profiler.timestamps.is_some();
        let has_pass_statistics = profiler.pass_statistics.is_some();

        let mut quad_scene = Scene::default();
        quad_scene.insert_primitive(solid_quad(0.0, 0.0, 32.0, 32.0, gpui::red()));
        quad_scene.finish();

        let mut builder = gpui::PathBuilder::fill();
        builder.move_to(gpui::point(gpui::px(0.), gpui::px(0.)));
        builder.line_to(gpui::point(gpui::px(16.), gpui::px(0.)));
        builder.line_to(gpui::point(gpui::px(16.), gpui::px(16.)));
        builder.close();
        let path = builder.build()?;
        let content_mask = ContentMask {
            bounds: gpui::Bounds {
                origin: gpui::point(gpui::px(0.), gpui::px(0.)),
                size: gpui::size(gpui::px(32.), gpui::px(32.)),
            },
        };
        let mut path_scene = Scene::default();
        path_scene.insert_primitive(solid_quad(0.0, 0.0, 32.0, 32.0, gpui::red()));
        path_scene.insert_primitive(PaintedPath::new(
            path,
            1.,
            content_mask,
            gpui::blue().into(),
        ));
        path_scene.finish();

        // More frames than one query set holds, to cover adding query sets.
        let frame_count = QueryPool::QUERIES_PER_SET as usize + 3;
        for frame in 0..frame_count {
            let scene = if frame % 2 == 0 {
                &quad_scene
            } else {
                &path_scene
            };
            renderer.render_scene(scene, device_size(32, 32))?;
        }
        renderer.render_scene_to_image(&quad_scene, device_size(32, 32))?;

        let stats = renderer.take_gpu_stats()?;
        let expected_frames = |supported: bool| if supported { frame_count } else { 0 };
        assert_eq!(stats.frame_times.len(), expected_frames(has_timestamps));
        assert_eq!(
            stats.fragment_shader_invocations.len(),
            expected_frames(has_pass_statistics)
        );
        // Invocations are deterministic, and adding a path draws more fragments.
        for (frame, invocations) in stats.fragment_shader_invocations.iter().enumerate() {
            assert_eq!(invocations, &stats.fragment_shader_invocations[frame % 2]);
        }
        if let [quad_frame, path_frame, ..] = stats.fragment_shader_invocations.as_slice() {
            assert!(path_frame > quad_frame && *quad_frame > 0);
        }

        assert!(renderer.take_gpu_stats()?.frame_times.is_empty());
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn rgb(image: &gpui::BgraImage, x: usize, y: usize) -> [u8; 3] {
        let [blue, green, red, _] = image.pixels()[y * usize::from(image.size().width) + x];
        [red, green, blue]
    }

    #[cfg(target_os = "linux")]
    fn backdrop_blur(x: f32, width: f32, height: f32, blur_radius: f32) -> gpui::BackdropBlur {
        let bounds = Bounds {
            origin: Point {
                x: x.into(),
                y: 0f32.into(),
            },
            size: Size {
                width: width.into(),
                height: height.into(),
            },
        };
        gpui::BackdropBlur {
            order: 0,
            blur_radius: blur_radius.into(),
            bounds,
            corner_radii: Corners::default(),
            content_mask: ContentMask { bounds },
            transformation: TransformationMatrix::unit(),
            opacity: 1.,
        }
    }

    /// Black on the left half, white on the right; the blur covers the middle half, and a
    /// red square painted after it sits inside it.
    #[cfg(target_os = "linux")]
    #[test]
    fn backdrop_blur_blurs_only_what_is_drawn_before_it_under_its_box() -> anyhow::Result<()> {
        // A radius wide enough to be blurred at a reduced size.
        for blur_radius in [3., 12.] {
            let mut renderer = WgpuHeadlessRenderer::new()?;
            let mut scene = Scene::default();
            scene.insert_primitive(solid_quad(0., 0., 64., 32., gpui::black()));
            scene.insert_primitive(solid_quad(64., 0., 64., 32., gpui::white()));
            scene.insert_primitive(backdrop_blur(32., 64., 32., blur_radius));
            scene.insert_primitive(solid_quad(84., 12., 8., 8., gpui::red()));
            scene.finish();
            let image = renderer.render_scene_to_image(&scene, device_size(128, 32))?;

            let gray = |[red, green, blue]: [u8; 3]| {
                assert!(
                    red.abs_diff(green) <= 2 && green.abs_diff(blue) <= 2,
                    "{red} {green} {blue}"
                );
                green
            };
            // Outside the box, nothing changes.
            assert_eq!(rgb(&image, 31, 16), [0, 0, 0], "{blur_radius}");
            assert_eq!(rgb(&image, 96, 16), [255, 255, 255], "{blur_radius}");
            // The edge between black and white is blurred symmetrically.
            let middle = gray(rgb(&image, 63, 26)) as i32 + gray(rgb(&image, 64, 26)) as i32;
            assert!((middle - 255).abs() <= 6, "{blur_radius}: {middle}");
            // The box's edges reflect what's inside, so no white reaches the black side.
            assert!(gray(rgb(&image, 33, 16)) <= 4, "{blur_radius}");
            assert!(gray(rgb(&image, 94, 26)) >= 251, "{blur_radius}");
            // What's painted after the blur is drawn over it, not blurred into it.
            assert_eq!(rgb(&image, 88, 16), [255, 0, 0], "{blur_radius}");
            gray(rgb(&image, 94, 16));
        }
        Ok(())
    }

    /// A black square with a smaller one on it, in a layer blurred at half opacity over
    /// white and clipped on the right, under a red square painted after it.
    #[cfg(target_os = "linux")]
    #[test]
    fn effect_layers_are_blurred_clipped_and_composited_as_one() -> anyhow::Result<()> {
        for blur_radius in [3., 12.] {
            let mut renderer = WgpuHeadlessRenderer::new()?;
            let mut scene = Scene::default();
            scene.insert_primitive(solid_quad(0., 0., 128., 64., gpui::white()));
            scene.push_effect_layer();
            scene.insert_primitive(solid_quad(48., 16., 32., 32., gpui::black()));
            scene.insert_primitive(solid_quad(56., 24., 16., 16., gpui::black()));
            let clip = solid_quad(0., 0., 96., 64., gpui::black()).bounds;
            scene.pop_effect_layer(gpui::LayerEffect {
                blur_radius: blur_radius.into(),
                color_filter: ColorFilter::default(),
                blend_mode: BlendMode::Normal,
                opacity: 0.5,
                offset: gpui::Point::default(),
                content_mask: ContentMask { bounds: clip },
                clip: None,
            });
            scene.insert_primitive(solid_quad(60., 28., 8., 8., gpui::red()));
            scene.finish();
            let image = renderer.render_scene_to_image(&scene, device_size(128, 64))?;

            assert_eq!(rgb(&image, 2, 2), [255, 255, 255], "{blur_radius}");
            // The blur spreads past the square, evenly on both sides, and stops at the clip.
            let [left, right] = [rgb(&image, 44, 32)[1], rgb(&image, 83, 32)[1]];
            assert!(
                left < 250 && left.abs_diff(right) <= 2,
                "{blur_radius}: {left} {right}"
            );
            assert_eq!(rgb(&image, 97, 32), [255, 255, 255], "{blur_radius}");
            // Painted after the layer, the red square is drawn over it, not blurred.
            assert_eq!(rgb(&image, 64, 32), [255, 0, 0], "{blur_radius}");
            if blur_radius == 3. {
                // The squares' overlap is no darker: the layer is composited as one.
                let overlap = rgb(&image, 58, 26)[1];
                assert!(overlap.abs_diff(128) <= 2, "{overlap}");
            }
        }
        Ok(())
    }

    /// Faded boxes on white, each a layer of two overlapping quads, all drawn before the white.
    /// Each lands over the ones it overlaps that are below it. A black square is painted over
    /// the fourth, and the last box over the square.
    #[cfg(target_os = "linux")]
    #[test]
    fn faded_layers_drawn_together_keep_their_opacity_and_place() -> anyhow::Result<()> {
        let mut scene = Scene::default();
        let target = solid_quad(0., 0., 72., 16., gpui::white());
        scene.insert_primitive(target);
        let faded_box = |scene: &mut Scene, x: f32, color: Hsla, opacity: f32| {
            scene.push_effect_layer();
            scene.insert_primitive(solid_quad(x, 0., 16., 16., gpui::green()));
            scene.insert_primitive(solid_quad(x, 0., 16., 16., color));
            scene.pop_effect_layer(gpui::LayerEffect {
                blur_radius: 0f32.into(),
                color_filter: ColorFilter::default(),
                blend_mode: BlendMode::Normal,
                opacity,
                offset: gpui::Point::default(),
                content_mask: target.content_mask,
                clip: None,
            });
        };
        faded_box(&mut scene, 0., gpui::black(), 0.5);
        faded_box(&mut scene, 8., gpui::red(), 0.5);
        faded_box(&mut scene, 24., gpui::blue(), 0.25);
        faded_box(&mut scene, 32., gpui::red(), 0.5);
        faded_box(&mut scene, 14., gpui::black(), 0.5);
        scene.insert_primitive(solid_quad(44., 0., 12., 16., gpui::black()));
        faded_box(&mut scene, 52., gpui::red(), 0.5);
        scene.finish();

        let size = device_size(72, 16);
        let image = WgpuHeadlessRenderer::new()?.render_scene_to_image(&scene, size)?;
        for (x, expected) in [
            (4, [128, 128, 128]),
            (12, [192, 64, 64]),
            (20, [128, 64, 64]),
            (28, [96, 96, 128]),
            (36, [223, 96, 128]),
            (42, [255, 128, 128]),
            (48, [0, 0, 0]),
            (54, [128, 0, 0]),
            (62, [255, 128, 128]),
        ] {
            let color = rgb(&image, x, 8);
            let close = color.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1);
            assert!(close, "at {x}: {color:?}, not {expected:?}");
        }
        Ok(())
    }

    /// A layer's sheared quad, antialiased past the layer's bounds, doesn't show in the
    /// transparent middle of the layer that starts where those end.
    #[cfg(target_os = "linux")]
    #[test]
    fn faded_layers_drawn_together_stay_out_of_each_other() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let target = solid_quad(0., 0., 160., 64., gpui::white());
        let content_mask = target.content_mask;
        let fade = |scene: &mut Scene, quads: [Quad; 3]| {
            scene.push_effect_layer();
            for quad in quads {
                scene.insert_primitive(Quad {
                    content_mask,
                    ..quad
                });
            }
            scene.pop_effect_layer(gpui::LayerEffect {
                blur_radius: 0f32.into(),
                color_filter: ColorFilter::default(),
                blend_mode: BlendMode::Normal,
                opacity: 0.9,
                offset: gpui::Point::default(),
                content_mask,
                clip: None,
            });
        };
        for degrees in (5..90).step_by(5) {
            let (sin, cos) = (degrees as f32).to_radians().sin_cos();
            // Rotated, then three times as wide, with its right corner at 119.99.
            let mut transformation = TransformationMatrix::unit();
            transformation.rotation_scale = [[3. * cos, -3. * sin], [sin, cos]];
            transformation.translation = [119.99 - 3. * (15. * cos + 12. * sin), 32.];
            let sheared = Quad {
                transformation,
                ..solid_quad(-15., -12., 30., 24., gpui::black())
            };
            let top = solid_quad(120., 0., 40., 2., gpui::blue());
            let bottom = solid_quad(120., 62., 40., 2., gpui::blue());
            let mut scene = Scene::default();
            scene.insert_primitive(target);
            fade(&mut scene, [sheared; 3]);
            fade(&mut scene, [top, top, bottom]);
            scene.finish();
            let size = device_size(160, 64);

            let image = renderer.render_scene_to_image(&scene, size)?;
            for y in 2..62 {
                assert_eq!(rgb(&image, 120, y), [255; 3], "{degrees} degrees, y {y}");
            }
        }
        Ok(())
    }

    /// A blurred layer that runs past the target is as solid at the target's edge as in its
    /// middle, while it still fades where it ends inside the target.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_blurred_layer_past_the_target_stays_solid_at_its_edges() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0., 0., 64., 32., gpui::white()));
        scene.push_effect_layer();
        scene.insert_primitive(solid_quad(-40., -40., 80., 112., gpui::black()));
        let target = solid_quad(0., 0., 64., 32., gpui::black()).bounds;
        scene.pop_effect_layer(gpui::LayerEffect {
            blur_radius: 6f32.into(),
            color_filter: ColorFilter::default(),
            blend_mode: BlendMode::Normal,
            opacity: 1.,
            offset: gpui::Point::default(),
            content_mask: ContentMask { bounds: target },
            clip: None,
        });
        scene.finish();
        let image = renderer.render_scene_to_image(&scene, device_size(64, 32))?;
        for (x, y) in [(0, 0), (0, 31), (20, 16)] {
            assert_eq!(rgb(&image, x, y), [0, 0, 0], "({x}, {y})");
        }
        let fading = rgb(&image, 40, 16)[0];
        assert!(fading > 100 && fading < 155, "{fading}");
        Ok(())
    }

    /// Only backdrop blurs that draw something on the target end a pass.
    #[cfg(target_os = "linux")]
    #[test]
    fn what_draws_nothing_on_the_target_doesnt_end_a_pass() {
        let off_target = |x: f32| ContentMask {
            bounds: solid_quad(x, 0., 16., 16., gpui::black()).bounds,
        };
        let mut scene = Scene::default();
        scene.insert_primitive(gpui::BackdropBlur {
            content_mask: off_target(100.),
            ..backdrop_blur(90., 20., 16., 4.)
        });
        scene.insert_primitive(backdrop_blur(0., 16., 16., 4.));
        scene.finish();
        let cursors = WgpuRendererCore::pass_end_quad_cursors(&scene, true, device_size(64, 32));
        assert_eq!(cursors.len(), 1);
    }

    /// A blur that isn't in the scene costs nothing and changes nothing.
    #[cfg(target_os = "linux")]
    #[test]
    fn scenes_without_blurs_need_no_blur_textures() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0., 0., 16., 16., gpui::red()));
        scene.finish();
        renderer.render_scene_to_image(&scene, device_size(16, 16))?;
        assert!(renderer.core.effect_textures.is_none());
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_reuses_target_for_same_size() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let target_texture = |renderer: &WgpuHeadlessRenderer| {
            renderer
                .render_target
                .as_ref()
                .map(|target| target.texture.clone())
        };

        renderer.render_scene(&Scene::default(), device_size(16, 16))?;
        let first = target_texture(&renderer);
        assert!(first.is_some());

        renderer.render_scene(&Scene::default(), device_size(16, 16))?;
        assert_eq!(target_texture(&renderer), first);

        renderer.render_scene(&Scene::default(), device_size(16, 17))?;
        assert_ne!(target_texture(&renderer), first);
        Ok(())
    }

    #[test]
    fn webgl_shader_is_valid_wgsl_without_storage_buffers() {
        assert!(!WEBGL_SHADERS.contains("var<storage"));
        validate_wgsl(WEBGL_SHADERS, naga::valid::Capabilities::empty());
    }

    #[test]
    fn storage_buffer_shader_is_valid_wgsl() {
        validate_wgsl(STORAGE_BUFFER_SHADERS, naga::valid::Capabilities::empty());
    }

    #[test]
    fn subpixel_storage_buffer_shader_is_valid_wgsl() {
        validate_wgsl(
            SUBPIXEL_STORAGE_BUFFER_SHADERS,
            naga::valid::Capabilities::DUAL_SOURCE_BLENDING,
        );
    }

    #[test]
    fn subpixel_webgl_shader_is_valid_wgsl_without_storage_buffers() {
        assert!(!SUBPIXEL_WEBGL_SHADERS.contains("var<storage"));
        validate_wgsl(
            SUBPIXEL_WEBGL_SHADERS,
            naga::valid::Capabilities::DUAL_SOURCE_BLENDING,
        );
    }

    fn validate_wgsl(source: &str, capabilities: naga::valid::Capabilities) {
        let module = naga::front::wgsl::parse_str(source).expect("shader should parse");
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), capabilities)
            .validate(&module)
            .expect("shader should validate");
    }

    #[test]
    fn webgl_record_sizes_match_shader_word_strides() {
        assert_eq!(std::mem::size_of::<Quad>(), 64 * 4);
        assert_eq!(std::mem::size_of::<Shadow>(), 38 * 4);
        assert_eq!(std::mem::size_of::<PathTile>(), 14 * 4);
        assert_eq!(std::mem::size_of::<PathCurve>(), 10 * 4);
        assert_eq!(std::mem::size_of::<PathPaint>(), 44 * 4);
        assert_eq!(std::mem::size_of::<Underline>(), 26 * 4);
        assert_eq!(std::mem::size_of::<MonochromeSprite>(), 32 * 4);
        assert_eq!(std::mem::size_of::<SubpixelSprite>(), 32 * 4);
        assert_eq!(std::mem::size_of::<PolychromeSprite>(), 34 * 4);
    }

    #[test]
    fn webgl_quad_layout_matches_fixed_decoder() {
        let quad = Quad {
            order: 41,
            border_style: BorderStyle::Dashed,
            bounds: Bounds {
                origin: Point {
                    x: 1.0.into(),
                    y: 2.0.into(),
                },
                size: Size {
                    width: 3.0.into(),
                    height: 4.0.into(),
                },
            },
            content_mask: ContentMask {
                bounds: Bounds {
                    origin: Point {
                        x: 5.0.into(),
                        y: 6.0.into(),
                    },
                    size: Size {
                        width: 7.0.into(),
                        height: 8.0.into(),
                    },
                },
            },
            background: linear_gradient(
                11.0,
                linear_color_stop(
                    Hsla {
                        h: 12.0,
                        s: 13.0,
                        l: 14.0,
                        a: 15.0,
                    },
                    16.0,
                ),
                linear_color_stop(
                    Hsla {
                        h: 17.0,
                        s: 18.0,
                        l: 19.0,
                        a: 20.0,
                    },
                    21.0,
                ),
            )
            .color_space(ColorSpace::Oklab),
            border_color: Hsla {
                h: 22.0,
                s: 23.0,
                l: 24.0,
                a: 25.0,
            },
            corner_radii: Corners {
                top_left: 26.0.into(),
                top_right: 27.0.into(),
                bottom_right: 28.0.into(),
                bottom_left: 29.0.into(),
            },
            border_widths: Edges {
                top: 30.0.into(),
                right: 31.0.into(),
                bottom: 32.0.into(),
                left: 33.0.into(),
            },
            transformation: {
                let mut transformation = TransformationMatrix::unit();
                transformation.rotation_scale = [[34.0, 35.0], [36.0, 37.0]];
                transformation.translation = [38.0, 39.0];
                transformation.perspective = [40.0, 41.0];
                transformation.w = 42.0;
                transformation
            },
        };

        let bytes = unsafe { WgpuRendererCore::instance_bytes(std::slice::from_ref(&quad)) };
        let words: &[u32] = bytemuck::cast_slice(bytes);
        assert_eq!(
            words,
            &[
                41,
                1,
                1.0_f32.to_bits(),
                2.0_f32.to_bits(),
                3.0_f32.to_bits(),
                4.0_f32.to_bits(),
                5.0_f32.to_bits(),
                6.0_f32.to_bits(),
                7.0_f32.to_bits(),
                8.0_f32.to_bits(),
                1,
                1,
                0,
                0,
                0,
                0,
                11.0_f32.to_bits(),
                12.0_f32.to_bits(),
                13.0_f32.to_bits(),
                14.0_f32.to_bits(),
                15.0_f32.to_bits(),
                16.0_f32.to_bits(),
                17.0_f32.to_bits(),
                18.0_f32.to_bits(),
                19.0_f32.to_bits(),
                20.0_f32.to_bits(),
                21.0_f32.to_bits(),
                17.0_f32.to_bits(),
                18.0_f32.to_bits(),
                19.0_f32.to_bits(),
                20.0_f32.to_bits(),
                21.0_f32.to_bits(),
                17.0_f32.to_bits(),
                18.0_f32.to_bits(),
                19.0_f32.to_bits(),
                20.0_f32.to_bits(),
                21.0_f32.to_bits(),
                0,
                0,
                0,
                0,
                0,
                22.0_f32.to_bits(),
                23.0_f32.to_bits(),
                24.0_f32.to_bits(),
                25.0_f32.to_bits(),
                26.0_f32.to_bits(),
                27.0_f32.to_bits(),
                28.0_f32.to_bits(),
                29.0_f32.to_bits(),
                30.0_f32.to_bits(),
                31.0_f32.to_bits(),
                32.0_f32.to_bits(),
                33.0_f32.to_bits(),
                34.0_f32.to_bits(),
                35.0_f32.to_bits(),
                36.0_f32.to_bits(),
                37.0_f32.to_bits(),
                38.0_f32.to_bits(),
                39.0_f32.to_bits(),
                40.0_f32.to_bits(),
                41.0_f32.to_bits(),
                42.0_f32.to_bits(),
                0,
            ]
        );
    }

    #[test]
    fn surface_formats_prefer_8_bit_non_srgb_formats() {
        use wgpu::TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb, Rgb10a2Unorm, Rgba8Unorm};

        let chosen = SurfaceFormats::choose(&[Bgra8UnormSrgb, Rgb10a2Unorm, Rgba8Unorm], true);
        assert_eq!(
            chosen,
            Some(SurfaceFormats {
                texture: Rgba8Unorm,
                view: Rgba8Unorm,
            })
        );
        let chosen = SurfaceFormats::choose(&[Bgra8UnormSrgb, Rgb10a2Unorm], true);
        assert_eq!(
            chosen,
            Some(SurfaceFormats {
                texture: Rgb10a2Unorm,
                view: Rgb10a2Unorm,
            })
        );
        let chosen = SurfaceFormats::choose(&[Bgra8Unorm], false);
        assert_eq!(chosen.map(SurfaceFormats::view_formats), Some(Vec::new()));
        assert_eq!(SurfaceFormats::choose(&[], true), None);
    }

    #[test]
    fn surface_formats_draw_to_srgb_only_surfaces_through_a_non_srgb_view() {
        use wgpu::TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb, Rgba8UnormSrgb};

        let chosen = SurfaceFormats::choose(&[Bgra8UnormSrgb, Rgba8UnormSrgb], true);
        let expected = SurfaceFormats {
            texture: Bgra8UnormSrgb,
            view: Bgra8Unorm,
        };
        assert_eq!(chosen, Some(expected));

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: expected.texture,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: 1,
            height: 1,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            view_formats: expected.view_formats(),
        };
        assert_eq!(SurfaceFormats::of(&config), expected);

        let chosen = SurfaceFormats::choose(&[Bgra8UnormSrgb], false);
        assert_eq!(
            chosen,
            Some(SurfaceFormats {
                texture: Bgra8UnormSrgb,
                view: Bgra8UnormSrgb,
            })
        );
    }
}
