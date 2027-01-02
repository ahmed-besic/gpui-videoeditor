//! Headless GPUI rendering: single-worker loop that reads frame N back while the GPU draws N+1,
//! BGRA->YUV420p conversion on the GPU (or AVX2/NEON from the mapped frame, next to a software
//! GPU), async writer thread, and atomic temp outputs.
//! Once a frame has audio nodes, the mix is made and encoded alongside; it's muxed in at the end.

use std::{
    cell::{Cell, OnceCell, RefCell},
    fs::{self, File},
    io::{self, BufWriter, Write},
    ops::Range,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    rc::Rc,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use gpui::{
    AnyWindowHandle, AppContext as _, BgraImage, Context, Entity, HeadlessAppContext, IntoElement,
    ParentElement as _, Render, Styled as _, Window, black, div, px, relative, size,
};
use gpui_renderer_wgpu::{CosmicTextSystem, WgpuHeadlessRenderer, wgpu::DeviceType};
use serde::Deserialize;

use crate::{
    assets::{self, Assets, SvgStats, Warning},
    bridge::{Bridge, Measured, Probes},
    js::{Meta, Scene},
    media::{self, AudioEvent, Format, Loudness, MediaInfo},
    tree::{Element, Kind, Node},
    watched::Watched,
};

/// Recycled frame buffers shared between the render thread and async writer thread.
const WRITE_QUEUE_BUFFERS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// The whole video as soon as possible, for judging everything but its pixels: smaller, with
    /// fewer frames and no motion blur (`DRAFT_SIDE`, `DRAFT_FPS`; `ultrafast`, CRF 23).
    Draft,
    /// Default balanced encoding (`veryfast` with a coarse motion search, CRF 18).
    Standard,
    /// High archival quality (the same, CRF 16).
    High,
    /// Bit-exact lossless RGB (`libx264rgb`, `ultrafast`, CRF 0).
    Lossless,
}

impl Quality {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "draft" => Ok(Self::Draft),
            "standard" => Ok(Self::Standard),
            "high" => Ok(Self::High),
            "lossless" => Ok(Self::Lossless),
            _ => bail!("invalid quality '{s}': expected draft, standard, high, or lossless"),
        }
    }
}

/// The most a draft draws: pixels on its shorter side (layout doesn't depend on them), and frames
/// a second, fewer where drawing them is slow.
const DRAFT_SIDE: f32 = 540.;
const DRAFT_FPS: f64 = 30.;
const DRAFT_FPS_SOFTWARE: f64 = 20.;

/// x264's presets, fastest first.
#[rustfmt::skip]
const X264_PRESETS: &[&str] = &[
    "ultrafast", "superfast", "veryfast", "faster", "fast", "medium", "slow", "slower", "veryslow",
    "placebo",
];

/// `--preset`: an x264 preset, overriding the quality level's.
pub fn x264_preset(s: &str) -> Result<&'static str> {
    X264_PRESETS
        .iter()
        .find(|p| **p == s)
        .copied()
        .with_context(|| format!("invalid preset '{s}': expected {}", X264_PRESETS.join(", ")))
}

/// `--encoder`: who encodes an mp4.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoder {
    /// x264.
    Cpu,
    /// The GPU's H.264 encoder, whatever the GPU and quality, or x264 if it doesn't work here.
    Gpu,
}

impl Encoder {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "cpu" => Ok(Self::Cpu),
            "gpu" => Ok(Self::Gpu),
            _ => bail!("invalid encoder '{s}': expected cpu or gpu"),
        }
    }
}

/// PCI vendors.
const NVIDIA: u32 = 0x10de;
const INTEL: u32 = 0x8086;
const AMD: u32 = 0x1002;

/// ffmpeg's arguments for the H.264 encoder of `vendor`'s GPUs, at a constant quality. None for
/// Apple's: x264 is faster on its chips.
fn gpu_encoder(vendor: u32, quality: Quality) -> Option<String> {
    let qp = match quality {
        Quality::Draft => 27,
        Quality::Standard => 21,
        Quality::High => 18,
        Quality::Lossless => return None,
    };
    match vendor {
        NVIDIA => Some(format!(
            "-c:v h264_nvenc -preset p4 -tune hq -rc vbr -cq {qp} -b:v 0 -g 250 -bf 3"
        )),
        INTEL | AMD if cfg!(target_os = "linux") => Some(format!(
            "-vaapi_device /dev/dri/renderD128 -vf format=nv12,hwupload -c:v h264_vaapi \
             -rc_mode CQP -qp {qp} -g 250 -bf 2 -async_depth 4"
        )),
        _ => None,
    }
}

const BT709_TAGS: [&str; 8] = [
    "-colorspace",
    "bt709",
    "-color_primaries",
    "bt709",
    "-color_trc",
    "bt709",
    "-color_range",
    "tv",
];

/// ffmpeg, reading `meta`-sized raw frames from stdin.
fn ffmpeg_raw(meta: Meta, pipe: PixelPipe) -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt"])
        .arg(match pipe {
            PixelPipe::Yuv420p => "yuv420p",
            PixelPipe::Bgra | PixelPipe::StraightBgra => "bgra",
        })
        .args(["-s", &format!("{}x{}", meta.width, meta.height)])
        .args(["-r", &meta.fps.to_string()]);
    if pipe == PixelPipe::Yuv420p {
        // Tag raw YUV input as BT.709 tv-range so ffmpeg does not insert a
        // BT.601->BT.709 swscale conversion and propagates all VUI/colr tags.
        cmd.args(BT709_TAGS);
    }
    cmd.args(["-i", "-"]);
    cmd
}

/// Whether the GPU encoder with these ffmpeg arguments works here: it encodes one frame.
fn encodes(args: &str, meta: Meta) -> bool {
    let mut cmd = ffmpeg_raw(meta, PixelPipe::Yuv420p);
    cmd.args(args.split_whitespace()).args(["-f", "null", "-"]);
    let Ok(mut child) = cmd.stdin(Stdio::piped()).stderr(Stdio::null()).spawn() else {
        return false;
    };
    let frame = vec![0; frame_byte_len(meta, PixelPipe::Yuv420p)];
    // Writing fails when ffmpeg does, which its status tells. Then stdin closes: the video ends.
    let _ = child.stdin.take().map(|mut stdin| stdin.write_all(&frame));
    child.wait().is_ok_and(|status| status.success())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    /// Opaque BGRA frames, unencoded.
    Raw,
    Encoded(Format),
}

impl OutputFormat {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "raw" => Ok(Self::Raw),
            _ => Format::parse(s)
                .map(Self::Encoded)
                .map_err(|e| anyhow!("{e}, or raw")),
        }
    }

    pub fn default_output(self) -> &'static str {
        match self {
            Self::Raw => "out.bgra",
            Self::Encoded(Format::Mp4) => "out.mp4",
            Self::Encoded(Format::MovProres4444) => "out.mov",
            Self::Encoded(Format::WebmVp9Alpha) => "out.webm",
            Self::Encoded(Format::PngSeq) => "out-%05d.png",
            Self::Encoded(Format::Gif) => "out.gif",
        }
    }

    /// Formats with an alpha channel render on a transparent background.
    pub fn transparent(self) -> bool {
        match self {
            Self::Raw | Self::Encoded(Format::Mp4) => false,
            Self::Encoded(
                Format::MovProres4444 | Format::WebmVp9Alpha | Format::PngSeq | Format::Gif,
            ) => true,
        }
    }

    fn has_audio(self) -> bool {
        matches!(
            self,
            Self::Encoded(Format::Mp4 | Format::MovProres4444 | Format::WebmVp9Alpha)
        )
    }

    /// Fails unless `out` suits the format, before anything renders: alpha formats need their
    /// own container (an `.mp4` would silently drop the alpha), and a PNG sequence needs a frame
    /// number pattern like `%05d`.
    pub fn check_output(self, out: &str) -> Result<()> {
        let expected = match self {
            Self::Raw | Self::Encoded(Format::Mp4) => return Ok(()),
            Self::Encoded(Format::MovProres4444) => "mov",
            Self::Encoded(Format::WebmVp9Alpha) => "webm",
            Self::Encoded(Format::Gif) => "gif",
            Self::Encoded(Format::PngSeq) => {
                if png_seq_path(out, 0).is_none() {
                    bail!(
                        "png-seq writes one file per frame, so -o needs a frame number pattern \
                         like out-%05d.png, not '{out}'"
                    );
                }
                "png"
            }
        };
        let ext = Path::new(out).extension().and_then(|e| e.to_str());
        if !ext.is_some_and(|e| e.eq_ignore_ascii_case(expected)) {
            bail!("this format writes .{expected} files; -o '{out}' doesn't end in .{expected}");
        }
        Ok(())
    }

    /// Why `out` can't carry the scene's audio, for a format that has audio.
    fn audio_problem(self, out: &str) -> Option<String> {
        if !self.has_audio() {
            return None;
        }
        if temp_output_path(Path::new(out)).is_none() {
            return Some(format!(
                "audio can't be added when writing to {out}; write to a file"
            ));
        }
        media::audio_codec(Path::new(out))
            .is_none()
            .then(|| format!("{out} can't hold audio: write to .mp4, .mov or .webm"))
    }
}

/// A PNG sequence pattern's path for frame `n`: its one `%d` or `%0Nd` replaced. `None` if the
/// pattern doesn't have exactly one.
fn png_seq_path(pattern: &str, n: u32) -> Option<String> {
    let (head, rest) = pattern.split_once('%')?;
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let tail = rest[digits..].strip_prefix('d')?;
    if tail.contains('%') {
        return None;
    }
    let width: usize = match &rest[..digits] {
        "" => 0,
        w if w.starts_with('0') => w.parse().ok()?,
        _ => return None,
    };
    Some(format!("{head}{n:0width$}{tail}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PixelPipe {
    Yuv420p,
    Bgra,
    /// BGRA with straight alpha, from a transparent render's premultiplied pixels.
    StraightBgra,
}

impl PixelPipe {
    /// What it keeps of a frame drawn at this size: yuv420p needs even sides, so a draft of an
    /// odd size loses its last row or column.
    fn frame_size(self, width: u32, height: u32) -> (u32, u32) {
        match self {
            Self::Yuv420p => (width & !1, height & !1),
            Self::Bgra | Self::StraightBgra => (width, height),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RenderConfig {
    pub quality: Quality,
    /// mp4's x264 preset instead of the quality level's.
    pub preset: Option<&'static str>,
    /// `None` picks what's faster at the same quality.
    pub encoder: Option<Encoder>,
    pub format: OutputFormat,
    /// `None` keeps the scene's `meta.motionBlur`.
    pub blur: Option<BlurFlags>,
}

impl RenderConfig {
    fn pixel_pipe(self) -> PixelPipe {
        match (self.format, self.quality) {
            _ if self.format.transparent() => PixelPipe::StraightBgra,
            (OutputFormat::Raw, _) | (_, Quality::Lossless) => PixelPipe::Bgra,
            (OutputFormat::Encoded(_), _) => PixelPipe::Yuv420p,
        }
    }

    /// The GPU encoder to try before x264. Without `--encoder`, only where it was compared with
    /// x264 and won: Intel's, and not for drafts, whose x264 settings are as fast.
    fn gpu_encoder(self, vendor: u32) -> Option<String> {
        let compared = vendor == INTEL && self.quality != Quality::Draft && self.preset.is_none();
        match self.encoder {
            _ if self.format != OutputFormat::Encoded(Format::Mp4) => None,
            Some(Encoder::Cpu) => None,
            None if !compared => None,
            _ => gpu_encoder(vendor, self.quality),
        }
    }
}

/// Motion blur: each frame is the mean, in linear light, of `samples` subframes spread over the
/// shutter. Like a film camera's, the shutter opens at the frame's time and stays open for
/// `shutter / 360` of a frame. Time moves on between subframes, but what's active (sequences,
/// loops, transitions), `useFrame()` and the `Math.random` seed follow the frame's time, so cuts
/// stay hard and the last frame stays whole.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MotionBlur {
    pub samples: u32,
    /// Degrees.
    pub shutter: f64,
}

impl Default for MotionBlur {
    fn default() -> Self {
        Self {
            samples: 8,
            shutter: 180.,
        }
    }
}

/// `--motion-blur [S]` and `--shutter DEG`. Either one turns motion blur on; what they give
/// overrides the scene's `meta.motionBlur`.
#[derive(Clone, Copy, Debug)]
pub struct BlurFlags {
    pub samples: Option<u32>,
    pub shutter: Option<f64>,
}

impl MotionBlur {
    pub fn validate(self) -> Result<Self> {
        ensure!(
            (1..=64).contains(&self.samples),
            "motion blur samples must be 1 to 64, not {}",
            self.samples
        );
        ensure!(
            self.shutter > 0. && self.shutter <= 360.,
            "the shutter angle must be more than 0 and at most 360 degrees, not {}",
            self.shutter
        );
        Ok(self)
    }

    /// The blur to render with: the scene's, with the command line's `flags` on top.
    pub fn choose(scene: Option<Self>, flags: Option<BlurFlags>) -> Result<Option<Self>> {
        let Some(flags) = flags else {
            return Ok(scene);
        };
        let base = scene.unwrap_or_default();
        let blur = Self {
            samples: flags.samples.unwrap_or(base.samples),
            shutter: flags.shutter.unwrap_or(base.shutter),
        };
        blur.validate().map(Some)
    }
}

/// What to draw for one frame: one tree, or with motion blur, runs of identical subframes, each
/// drawn once and weighted by its length.
pub type Exposure = Vec<(Node, u32)>;

/// The exposure of the frame at `t`. Static stretches give one run, so they cost one draw.
pub fn exposure(scene: &Scene, t: f64, blur: Option<MotionBlur>) -> Result<Exposure> {
    let Some(blur) = blur else {
        return Ok(vec![(scene.frame(t)?, 1)]);
    };
    let step = blur.shutter / 360. / f64::from(blur.samples) / scene.meta.fps;
    let mut runs: Exposure = Vec::new();
    for k in 0..blur.samples {
        let tree = scene.subframe(t + f64::from(k) * step, t)?;
        match runs.last_mut() {
            Some((last, n)) if same_picture(last, &tree) => *n += 1,
            _ => runs.push((tree, 1)),
        }
    }
    Ok(runs)
}

/// Whether two trees draw the same picture: equal but for audio, which isn't drawn (and whose
/// times move on even when nothing on screen does).
fn same_picture(a: &Node, b: &Node) -> bool {
    let (Node::Element(a), Node::Element(b)) = (a, b) else {
        return a == b;
    };
    fn drawn(e: &Element) -> impl Iterator<Item = &Node> {
        let audio = |c: &&Node| {
            matches!(
                c,
                Node::Element(Element {
                    kind: Kind::Audio { .. },
                    ..
                })
            )
        };
        e.children.iter().filter(move |c| !audio(c))
    }
    a.kind == b.kind
        && a.class == b.class
        && a.style == b.style
        && a.id == b.id
        && drawn(a).count() == drawn(b).count()
        && drawn(a).zip(drawn(b)).all(|(a, b)| same_picture(a, b))
}

fn has_video(node: &Node) -> bool {
    match node {
        Node::Element(e) => {
            matches!(e.kind, Kind::Video { .. }) || e.children.iter().any(has_video)
        }
        Node::Text(_) => false,
    }
}

/// x264's `-threads`: its own choice (0) next to a hardware GPU.
fn x264_threads(software_gpu: bool) -> u32 {
    if !software_gpu {
        return 0;
    }
    // x264 defaults to 1.5x logical cores, allocating extra lookahead buffers (~70-80 MB)
    // and contending with llvmpipe. Use cores - 1, clamped to 2..=6 (4 on a 5-core host).
    let cores = thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(4);
    cores.saturating_sub(1).clamp(2, 6)
}

/// The root view: whatever tree the current frame produced. It keeps the tree, so any redraw
/// paints the same frame.
struct Root {
    tree: Option<Node>,
    /// Set while `Renderer::inspect` draws.
    probes: Option<Probes>,
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let children = match (&self.tree, &self.probes) {
            (Some(tree), None) => Bridge::new(cx).root(tree),
            (Some(tree), Some(probes)) => Bridge::new(cx).probing(probes.clone()).root(tree),
            (None, _) => Vec::new(),
        };
        // The page: a block with Tailwind's base text style.
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .font_family(assets::SANS)
            .text_size(px(16.))
            .line_height(relative(1.5))
            .text_color(black())
            .children(children)
    }
}

pub struct Renderer {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    root: Entity<Root>,
    transparent: bool,
    scale: f32,
    /// The last frame was a motion-blurred one, so it isn't what the root's tree draws.
    blurred: bool,
    /// Frames draw on the CPU (llvmpipe, WARP).
    pub software: bool,
    /// The GPU's PCI vendor.
    vendor: u32,
    /// Whether the GPU converts frames to yuv420p. A software GPU could, but slower than
    /// `bgra_to_yuv420p`.
    packs_yuv: bool,
    /// Makes the GPU convert the frames submitted while it's set.
    pack_yuv: Rc<Cell<bool>>,
    /// Motion blur's running sums, kept to reuse their memory.
    sums: Accumulator,
    pub timings: Timings,
}

#[derive(Default, Clone)]
pub struct Timings {
    /// The GPU adapter and backend frames were drawn with, e.g. `NVIDIA GeForce RTX 2060 (Dx12)`.
    pub gpu: String,
    /// ffmpeg's arguments for the GPU's encoder, if it encoded.
    pub gpu_encoder: Option<String>,
    /// How SVGs draw, and why (see `svg_route`).
    pub svg_route: &'static str,
    /// The frame size in pixels.
    pub size: (u32, u32),
    /// The written video's: a draft's can be lower than the scene's.
    pub fps: f64,
    pub frames: u32,
    pub js: Duration,
    pub layout_paint: Duration,
    pub gpu_readback: Duration,
    pub color_convert: Duration,
    pub pipe_write: Duration,
    /// Parts of `layout_paint` and the SVG caches' hits; see `SvgStats`.
    pub svg: SvgStats,
}

impl Timings {
    /// On stderr: `--format raw -o -` writes the video to stdout.
    pub fn report(&self, out: &str, total: Duration) {
        let (width, height) = self.size;
        let seconds = f64::from(self.frames) / self.fps;
        eprintln!("wrote {out} ({width}×{height}): {} frames, {seconds:.2}s", self.frames);
        let n = self.frames.max(1);
        let per = |d: Duration| d.as_secs_f64() * 1000. / f64::from(n);
        eprintln!(
            "frames={} total={:.2}s ({:.1} fps) gpu={} | per frame ms: js={:.2} layout+paint={:.2} gpu+readback={:.2} convert={:.2} pipe_write={:.2}",
            self.frames,
            total.as_secs_f64(),
            f64::from(self.frames) / total.as_secs_f64(),
            self.gpu,
            per(self.js),
            per(self.layout_paint),
            per(self.gpu_readback),
            per(self.color_convert),
            per(self.pipe_write),
        );
    }
}

/// Whether SVGs draw as GPU paths where they can (#82), and why. On hardware GPUs they do; a
/// software renderer (llvmpipe, SwiftShader, WARP) shades the paths slower than resvg rasterizes
/// them. `GVE_SVG_GPU=1` or `0` forces either route.
fn svg_route(software: bool) -> (bool, &'static str) {
    match std::env::var("GVE_SVG_GPU").as_deref() {
        Ok("1") => (true, "paths (GVE_SVG_GPU=1)"),
        Ok("0") => (false, "resvg (GVE_SVG_GPU=0)"),
        _ if software => (false, "resvg (software GPU)"),
        _ => (true, "paths (hardware GPU)"),
    }
}

impl Renderer {
    /// A renderer for `meta`-sized frames of the scene in the `project` folder. A `transparent`
    /// one starts frames from transparent instead of black, and reads them back premultiplied.
    pub fn new(meta: Meta, project: &Path, transparent: bool) -> Result<Self> {
        Self::build(meta, project, transparent, true, Rc::default())
    }

    /// `new`, noting in `watched` the project files it reads or misses, even if it fails.
    pub fn new_watched(meta: Meta, project: &Path, watched: Rc<RefCell<Watched>>) -> Result<Self> {
        Self::build(meta, project, false, true, watched)
    }

    /// A layout-only renderer for `gve check` and `gve inspect`: uses the same text system and
    /// asset loading, without initializing Vulkan/wgpu or compiling shaders.
    pub fn new_layout_only(meta: Meta, project: &Path) -> Result<Self> {
        Self::build(meta, project, false, false, Rc::default())
    }

    fn build(
        meta: Meta,
        project: &Path,
        transparent: bool,
        gpu: bool,
        watched: Rc<RefCell<Watched>>,
    ) -> Result<Self> {
        // Bundled and project fonts only, so output doesn't depend on the machine's fonts.
        let mut fonts = assets::fonts(project, &mut watched.borrow_mut())?;
        // The bundled Inter doesn't fill in for characters other fonts lack, so text that doesn't
        // ask for it draws as it did without it.
        let named_only: &[_] = match assets::add_inter(&mut fonts) {
            true => &[assets::INTER],
            false => &[],
        };
        let faces = assets::faces(&fonts);
        let text_system = Arc::new(CosmicTextSystem::new_with_named_only_fonts(
            assets::SANS,
            named_only,
        ));
        // Set when the window opens and its renderer is made: its name, vendor, whether it's
        // software, and whether it converts frames.
        let adapter = Rc::new(OnceCell::new());
        let pack_yuv = Rc::new(Cell::new(false));
        let mut cx = if gpu {
            let (adapter, pack_yuv) = (adapter.clone(), pack_yuv.clone());
            HeadlessAppContext::with_platform(text_system, Arc::new(()), move || {
                let renderer = WgpuHeadlessRenderer::new()?;
                let info = renderer.adapter_info();
                let name = format!("{} ({:?})", info.name, info.backend);
                let software = info.device_type == DeviceType::Cpu;
                let packs = !software && renderer.can_pack_yuv420p(meta.width, meta.height);
                let _ = adapter.set((name, info.vendor, software, packs));
                let renderer = renderer.with_yuv420p_readback(pack_yuv.clone());
                Ok(Some(Box::new(if transparent {
                    renderer.with_transparent_background()
                } else {
                    renderer
                })))
            })
        } else {
            HeadlessAppContext::new(text_system)
        };
        // The app's text system is the one windows use; register before the first draw.
        let families = cx.update(|cx| -> Result<_> {
            cx.text_system().add_fonts(fonts)?;
            Ok(cx.text_system().all_font_names())
        })?;
        let canvas = size(meta.width as f32, meta.height as f32);
        cx.update(|cx| {
            cx.set_global(Assets::new(
                project.to_path_buf(),
                families,
                faces,
                canvas,
                watched,
            ))
        });
        let window_size = canvas.map(px);
        let window = cx.open_window(window_size, |_, cx| {
            cx.new(|_| Root {
                tree: None,
                probes: None,
            })
        })?;
        let root = window.entity(&cx).context("window has no root view")?;
        let window = window.into();
        // The test window defaults to a 2x display; one logical pixel must be one video pixel.
        cx.simulate_window_scale_factor_change(window, 1.0);
        let (gpu, vendor, software, packs_yuv) =
            (adapter.get().cloned()).unwrap_or((String::new(), 0, true, false));
        let (svg_paths, svg_route) = svg_route(software);
        cx.update(|cx| cx.global_mut::<Assets>().svg_paths = svg_paths);
        Ok(Self {
            cx,
            window,
            root,
            transparent,
            scale: 1.0,
            blurred: false,
            software,
            vendor,
            packs_yuv,
            pack_yuv,
            sums: Accumulator::default(),
            timings: Timings {
                gpu,
                svg_route,
                ..Timings::default()
            },
        })
    }

    /// Draws `tree` and reads the frame back, with straight alpha. Images, SVGs and video frames
    /// load synchronously while drawing, so the first draw is complete: there's no pending work
    /// to settle.
    pub fn render_frame(&mut self, tree: Node) -> Result<BgraImage> {
        self.render_exposure(vec![(tree, 1)])
    }

    /// Like `render_frame`, for a frame's [`exposure`]: with motion blur, the mean of its
    /// subframes.
    pub fn render_exposure(&mut self, exposure: Exposure) -> Result<BgraImage> {
        let pipe = match self.transparent {
            true => PixelPipe::StraightBgra,
            false => PixelPipe::Bgra,
        };
        let mut pixels = Vec::new();
        let (width, height) = self.render_frame_into(exposure, pipe, &mut pixels)?;
        BgraImage::from_bgra(width, height, pixels)
    }

    /// Rasterizes later frames at `scale` times the video size (Studio's smaller previews, drafts).
    /// Layout stays in video pixels; 1.0, the default, is the exported frame.
    pub fn set_scale(&mut self, scale: f32) {
        if self.scale == scale {
            return;
        }
        // Clear the previous tree so the resize callback triggered by a scale change doesn't
        // redraw a stale frame.
        self.root.update(&mut self.cx, |root, _| root.tree = None);
        self.scale = scale;
        self.cx.simulate_window_scale_factor_change(self.window, scale);
    }

    /// Resizes the renderer's window and sets its scale factor, reusing the GPU context and fonts.
    pub fn resize(&mut self, width: u32, height: u32, scale: f32) -> Result<()> {
        let canvas = size(width as f32, height as f32);
        // Clear the previous tree and any failure before resizing: `simulate_window_scale_factor_change`
        // triggers a redraw, which must not repaint a stale (possibly failing) tile.
        self.root.update(&mut self.cx, |root, _| root.tree = None);
        self.cx.update(|cx| {
            let assets = cx.global_mut::<Assets>();
            assets.take_failure();
            assets.set_canvas(canvas);
        });
        self.cx
            .update_window(self.window, |_, window, _| window.resize(canvas.map(px)))?;
        self.scale = scale;
        self.cx
            .simulate_window_scale_factor_change(self.window, scale);
        Ok(())
    }

    /// Registers an in-memory raster image for `<img src={key}>` without touching disk.
    pub fn insert_raster(&mut self, key: String, image: Arc<gpui::RenderImage>) {
        self.cx
            .update(|cx| cx.global_mut::<Assets>().insert_raster(key, image));
    }

    /// A project media file's streams, kept for the next frame drawn.
    pub fn probe(&mut self, src: &str) -> Result<MediaInfo, String> {
        self.cx.update(|cx| cx.global_mut::<Assets>().probe(src))
    }

    /// Lays `tree` out, recording every element's and text block's box. It's painted only if it
    /// has videos: that decodes their frames, which can fail.
    pub fn inspect(&mut self, tree: Node) -> Result<Vec<Measured>> {
        let probes = Probes::default();
        self.root
            .update(&mut self.cx, |root, _| root.probes = Some(probes.clone()));
        self.cx.update_window(self.window, |_, window, _| {
            window.set_layout_only(!has_video(&tree))
        })?;
        let drawn = self.draw_tree(tree);
        self.cx
            .update_window(self.window, |_, window, _| window.set_layout_only(false))?;
        self.root.update(&mut self.cx, |root, _| root.probes = None);
        drawn?;
        Ok(std::mem::take(&mut probes.borrow_mut().boxes))
    }

    /// `render_frame` that also records the boxes `inspect` does, in the same draw (Studio's
    /// paused frame).
    pub fn render_measured(&mut self, tree: Node) -> Result<(BgraImage, Vec<Measured>)> {
        let probes = Probes::default();
        self.root
            .update(&mut self.cx, |root, _| root.probes = Some(probes.clone()));
        let frame = self.render_frame(tree);
        self.root.update(&mut self.cx, |root, _| root.probes = None);
        Ok((frame?, std::mem::take(&mut probes.borrow_mut().boxes)))
    }

    /// Takes back the `Node` tree last passed to `inspect` or `render_frame`, avoiding a clone.
    pub fn take_tree(&mut self) -> Option<Node> {
        self.root.update(&mut self.cx, |root, _| root.tree.take())
    }

    /// From now on, keeps warnings for `take_warnings` instead of printing them.
    pub fn collect_warnings(&mut self) {
        self.cx
            .update(|cx| cx.global_mut::<Assets>().collected = Some(Vec::new()));
    }

    /// The warnings collected since the last call.
    pub fn take_warnings(&mut self) -> Vec<Warning> {
        self.cx.update(|cx| {
            cx.global_mut::<Assets>()
                .collected
                .as_mut()
                .map(std::mem::take)
                .unwrap_or_default()
        })
    }

    fn draw_tree(&mut self, tree: Node) -> Result<()> {
        let root = self.root.clone();
        let failure = self.cx.update_window(self.window, |_, window, cx| {
            root.update(cx, |root, _| root.tree = Some(tree));
            window.refresh();
            window.draw(cx).clear(cx);
            cx.global_mut::<Assets>().take_failure()
        })?;
        match failure {
            Some(failure) => Err(failure.into()),
            None => Ok(()),
        }
    }

    /// Draws `exposure` into `dst` as `pipe`. Returns the frame's size in device pixels.
    fn render_frame_into(
        &mut self,
        exposure: Exposure,
        pipe: PixelPipe,
        dst: &mut Vec<u8>,
    ) -> Result<(u32, u32)> {
        let runs = match <[_; 1]>::try_from(exposure) {
            Ok([(tree, _)]) => {
                self.submit_frame(tree, pipe)?;
                return self.read_submitted(pipe, dst);
            }
            Err(runs) => runs,
        };
        self.timings.frames += 1;
        self.blurred = true;
        // Taken, so a failed draw drops a half-summed frame.
        let mut sums = std::mem::take(&mut self.sums);
        let premultiplied = self.transparent;
        let mut size = (0, 0);
        // The GPU draws one subframe while the one before it is summed.
        let mut runs = runs.into_iter();
        let mut in_flight = None;
        loop {
            let next = runs
                .next()
                .map(|(tree, weight)| (self.submit(tree), weight));
            if let Some(weight) = in_flight.take() {
                size = self.read(|mapped, width, height, stride, is_rgba| {
                    let size = (width, height, stride);
                    sums.add(mapped, size, is_rgba, premultiplied, weight);
                })?;
            }
            let Some((submitted, weight)) = next else {
                break;
            };
            submitted?;
            in_flight = Some(weight);
        }
        let start = Instant::now();
        let mean = sums.finish();
        // The mean has straight alpha already.
        let pipe = match pipe {
            PixelPipe::StraightBgra => PixelPipe::Bgra,
            pipe => pipe,
        };
        convert(pipe, mean, size.0, size.1, size.0 * 4, false, dst);
        self.timings.color_convert += start.elapsed();
        self.sums = sums;
        Ok(size)
    }

    /// Whether `tree` draws the same picture as the last frame, which can then be repeated.
    fn repeats(&mut self, tree: &Node) -> bool {
        let still = !self.blurred;
        self.root.update(&mut self.cx, |root, _| {
            still
                && root
                    .tree
                    .as_ref()
                    .is_some_and(|last| same_picture(last, tree))
        })
    }

    /// Whether the GPU converts sharp frames to `pipe`.
    fn packs(&self, pipe: PixelPipe) -> bool {
        self.packs_yuv && pipe == PixelPipe::Yuv420p
    }

    /// Draws `tree` and starts reading it back as `pipe` without waiting for the GPU. Up to two
    /// frames can be in flight; `read_submitted` collects them in order.
    fn submit_frame(&mut self, tree: Node, pipe: PixelPipe) -> Result<()> {
        self.timings.frames += 1;
        self.blurred = false;
        self.pack_yuv.set(self.packs(pipe));
        let submitted = self.submit(tree);
        self.pack_yuv.set(false);
        submitted
    }

    fn submit(&mut self, tree: Node) -> Result<()> {
        let start = Instant::now();
        self.draw_tree(tree)?;
        let after_draw = Instant::now();
        self.cx.submit_screenshot(self.window)?;
        self.timings.layout_paint += after_draw - start;
        self.timings.gpu_readback += after_draw.elapsed();
        Ok(())
    }

    /// Waits for the oldest frame passed to `submit_frame`, with the same `pipe`, and puts it in
    /// `dst`.
    fn read_submitted(&mut self, pipe: PixelPipe, dst: &mut Vec<u8>) -> Result<(u32, u32)> {
        let packed = self.packs(pipe);
        self.read(|mapped, width, height, stride, is_rgba| match packed {
            true => {
                dst.clear();
                dst.extend_from_slice(mapped);
            }
            false => convert(pipe, mapped, width, height, stride, is_rgba, dst),
        })
    }

    /// Waits for the oldest submitted frame and hands it to `read`. Returns its size.
    fn read(&mut self, mut read: impl FnMut(&[u8], u32, u32, u32, bool)) -> Result<(u32, u32)> {
        let start = Instant::now();
        let mut convert_dur = Duration::ZERO;
        let mut size = (0, 0);
        self.cx.read_submitted_screenshot(
            self.window,
            |mapped, width, height, stride, is_rgba| {
                let c_start = Instant::now();
                size = (width, height);
                read(mapped, width, height, stride, is_rgba);
                convert_dur = c_start.elapsed();
                Ok(())
            },
        )?;
        self.timings.color_convert += convert_dur;
        self.timings.gpu_readback += start.elapsed().saturating_sub(convert_dur);
        Ok(size)
    }
}

/// Converts a mapped frame for `pipe` into `dst`.
fn convert(
    pipe: PixelPipe,
    src: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    is_rgba: bool,
    dst: &mut Vec<u8>,
) {
    match pipe {
        PixelPipe::Yuv420p => {
            let (width, height) = pipe.frame_size(width, height);
            bgra_to_yuv420p(src, width, height, stride, is_rgba, dst)
        }
        PixelPipe::Bgra => copy_bgra_unpadded(src, width, height, stride, is_rgba, dst),
        PixelPipe::StraightBgra => {
            copy_bgra_unpadded(src, width, height, stride, is_rgba, dst);
            unpremultiply(dst);
        }
    }
}

enum WriterMsg {
    Frame(Vec<u8>),
    /// The last frame again.
    Repeat,
    Finish(Option<Soundtrack>),
}

/// The rendered range's audio, mixed and encoded on its own thread while the frames render, so
/// only a stream-copy mux is left once the video is encoded. The mix needs every frame's audio
/// nodes up front, so the thread runs the scene's JS once more (cheap next to drawing), like
/// Studio's soundtrack does.
struct Soundtrack {
    /// The encoded audio-only file next to the video's temp; deleted on drop.
    path: PathBuf,
    thread: Option<thread::JoinHandle<Result<()>>>,
    cancel: Arc<AtomicBool>,
}

impl Soundtrack {
    /// Starts on `frames` of the scene at `scene_path`, for an output whose temp is `video`.
    fn spawn(scene_path: &str, frames: Range<u32>, video: &Path) -> Result<Self> {
        let ext = video.extension().unwrap_or_default().to_string_lossy();
        let path = video.with_extension(format!("audio.{ext}"));
        let cancel = Arc::new(AtomicBool::new(false));
        let (scene_path, audio, cancelled) = (scene_path.to_owned(), path.clone(), cancel.clone());
        let thread = thread::Builder::new()
            .name("gve-audio".into())
            .spawn(move || -> Result<()> {
                let scene = Scene::load(&scene_path)?;
                // The render's own scene prints them.
                scene.collect_warnings();
                let project = project_dir(&scene_path);
                let fps = scene.meta.fps;
                let mut events = Vec::new();
                for index in frames.clone() {
                    if cancelled.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    let tree = scene.frame(f64::from(index) / fps)?;
                    media::collect_audio(&tree, index - frames.start, project, &mut events)?;
                }
                let wav = audio.with_extension("wav");
                let duration = f64::from(frames.end - frames.start) / fps;
                let result = media::mix(&events, fps, duration, &wav)
                    .and_then(|_| media::encode_audio(&wav, &audio));
                let _ = fs::remove_file(&wav);
                result
            })
            .context("spawning audio thread")?;
        Ok(Self {
            path,
            thread: Some(thread),
            cancel,
        })
    }

    /// Waits for the audio and muxes it with `video` into `out`.
    fn mux(mut self, video: &Path, out: &Path) -> Result<()> {
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .map_err(|_| anyhow!("audio thread panicked"))??;
        }
        media::mux(video, &self.path, out)
    }
}

impl Drop for Soundtrack {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}

enum SinkOutput {
    Ffmpeg {
        child: Child,
        stdin: Option<ChildStdin>,
    },
    RawFile(Option<BufWriter<File>>),
    RawStdout(BufWriter<io::Stdout>),
    Closed,
}

/// Output sink that writes file targets to a sibling temporary file and atomically renames on
/// success. Any failure or early drop kills ffmpeg and deletes the partial temp file.
struct FrameSink {
    output: SinkOutput,
    temp_path: Option<PathBuf>,
    final_path: PathBuf,
    /// A PNG sequence's frames so far, deleted if the render fails.
    png_frames: Option<Range<u32>>,
}

fn temp_output_path(out: &Path) -> Option<PathBuf> {
    if out == Path::new("-") {
        return None;
    }
    if out.exists() && !out.is_file() {
        // Don't rename over device nodes (e.g. /dev/null) or FIFOs.
        return None;
    }
    let parent = match out.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let pid = std::process::id();
    let name = match (out.file_stem(), out.extension()) {
        (Some(stem), Some(ext)) => format!(
            ".{}.{pid}.gve-tmp.{}",
            stem.to_string_lossy(),
            ext.to_string_lossy()
        ),
        _ => {
            let file_name = out.file_name()?.to_string_lossy();
            format!(".{file_name}.{pid}.gve-tmp")
        }
    };
    Some(parent.join(name))
}

impl FrameSink {
    /// A sink for frames `start..`.
    fn open(
        meta: Meta,
        config: RenderConfig,
        out: &str,
        start: u32,
        software_gpu: bool,
        gpu_encoder: Option<&str>,
    ) -> Result<Self> {
        let final_path = PathBuf::from(out);
        // A PNG sequence's path is a pattern; its files appear one by one.
        let temp_path = match config.format {
            OutputFormat::Encoded(Format::PngSeq) => None,
            _ => temp_output_path(&final_path),
        };
        let target_path = temp_path.as_deref().unwrap_or(final_path.as_path());
        let pipe = config.pixel_pipe();

        let output = match config.format {
            OutputFormat::Raw => {
                if out == "-" {
                    SinkOutput::RawStdout(BufWriter::with_capacity(1024 * 1024, io::stdout()))
                } else {
                    let file = File::create(target_path)
                        .with_context(|| format!("creating {}", target_path.display()))?;
                    SinkOutput::RawFile(Some(BufWriter::with_capacity(1024 * 1024, file)))
                }
            }
            OutputFormat::Encoded(Format::Mp4) => {
                let mut cmd = ffmpeg_raw(meta, pipe);
                if let Some(args) = gpu_encoder {
                    cmd.args(args.split_whitespace());
                } else {
                    let (codec, preset, crf, pix_fmt) = match config.quality {
                        Quality::Draft => ("libx264", "ultrafast", "23", "yuv420p"),
                        Quality::Standard => ("libx264", "veryfast", "18", "yuv420p"),
                        Quality::High => ("libx264", "veryfast", "16", "yuv420p"),
                        Quality::Lossless => ("libx264rgb", "ultrafast", "0", "bgr24"),
                    };
                    if config.preset.is_none() && preset == "veryfast" {
                        // Its finer motion search is for filmed pictures. Drawn ones look no
                        // better for it, take 40 to 90% more CPU and often come out larger.
                        cmd.args(["-x264-params", "subme=1:me=dia"]);
                    }
                    let preset = config.preset.unwrap_or(preset);
                    cmd.args(["-c:v", codec, "-preset", preset, "-crf", crf]);
                    cmd.args(["-pix_fmt", pix_fmt]);
                    cmd.args(["-threads", &x264_threads(software_gpu).to_string()]);
                }
                if pipe == PixelPipe::Yuv420p {
                    cmd.args(BT709_TAGS);
                }
                cmd.arg(target_path);

                spawn_ffmpeg(&mut cmd)?
            }
            OutputFormat::Encoded(format) => {
                let mut cmd = Command::new("ffmpeg");
                cmd.args(format.encoder_args(meta.width, meta.height, meta.fps, true));
                if format == Format::PngSeq {
                    // Files are numbered by frame, so a range continues a full render's.
                    cmd.args(["-start_number", &start.to_string()]);
                }
                spawn_ffmpeg(cmd.arg(target_path))?
            }
        };

        Ok(Self {
            output,
            temp_path,
            final_path,
            png_frames: (config.format == OutputFormat::Encoded(Format::PngSeq))
                .then_some(start..start),
        })
    }

    fn write_frame(&mut self, bytes: &[u8]) -> Result<()> {
        if let Some(frames) = &mut self.png_frames {
            frames.end += 1;
        }
        match &mut self.output {
            SinkOutput::Ffmpeg { stdin, .. } => stdin
                .as_mut()
                .context("ffmpeg stdin closed")?
                .write_all(bytes)
                .context("writing to ffmpeg"),
            SinkOutput::RawFile(w) => w
                .as_mut()
                .context("raw output closed")?
                .write_all(bytes)
                .context("writing raw frame"),
            SinkOutput::RawStdout(w) => w.write_all(bytes).context("writing raw frame to stdout"),
            SinkOutput::Closed => bail!("frame sink already closed"),
        }
    }

    /// Closes the output and moves it into place, adding `soundtrack` if there is one.
    fn finish(mut self, soundtrack: Option<Soundtrack>) -> Result<()> {
        let close_result = match std::mem::replace(&mut self.output, SinkOutput::Closed) {
            SinkOutput::Ffmpeg { mut child, stdin } => {
                drop(stdin);
                let status = child.wait().context("waiting for ffmpeg")?;
                if !status.success() {
                    Err(anyhow!("ffmpeg failed: {status}"))
                } else {
                    Ok(())
                }
            }
            SinkOutput::RawFile(mut w) => {
                let res = w
                    .as_mut()
                    .context("raw output closed")
                    .and_then(|writer| writer.flush().context("flushing raw output"));
                drop(w);
                res
            }
            SinkOutput::RawStdout(mut w) => w.flush().context("flushing raw stdout"),
            SinkOutput::Closed => Ok(()),
        };

        if let Err(err) = close_result {
            self.remove_partial();
            return Err(err);
        }

        // No temp: stdout, a device or a PNG sequence, none of which get audio.
        let Some(temp) = self.temp_path.take() else {
            return Ok(());
        };
        let result = match soundtrack {
            Some(soundtrack) => soundtrack.mux(&temp, &self.final_path),
            None => fs::rename(&temp, &self.final_path).with_context(|| {
                format!(
                    "renaming {} to {}",
                    temp.display(),
                    self.final_path.display()
                )
            }),
        };
        // Gone after a rename; the video stream after a mux.
        let _ = fs::remove_file(&temp);
        result
    }

    fn abort(&mut self) {
        match std::mem::replace(&mut self.output, SinkOutput::Closed) {
            SinkOutput::Ffmpeg { mut child, stdin } => {
                drop(stdin);
                let _ = child.kill();
                let _ = child.wait();
            }
            SinkOutput::RawFile(w) => drop(w),
            SinkOutput::RawStdout(w) => drop(w),
            SinkOutput::Closed => {}
        }
        self.remove_partial();
    }

    /// Deletes the temp output, or a PNG sequence's frames so far.
    fn remove_partial(&mut self) {
        if let Some(temp) = self.temp_path.take() {
            let _ = fs::remove_file(&temp);
        }
        let pattern = self.final_path.to_string_lossy();
        for n in self.png_frames.take().into_iter().flatten() {
            if let Some(path) = png_seq_path(&pattern, n) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

impl Drop for FrameSink {
    fn drop(&mut self) {
        if !matches!(self.output, SinkOutput::Closed) || self.temp_path.is_some() {
            // Not finished: a failure.
            self.abort();
        }
    }
}

fn spawn_ffmpeg(cmd: &mut Command) -> Result<SinkOutput> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .spawn()
        .context("spawning ffmpeg")?;
    let stdin = child.stdin.take().context("ffmpeg stdin")?;
    Ok(SinkOutput::Ffmpeg {
        child,
        stdin: Some(stdin),
    })
}

fn frame_byte_len(meta: Meta, pipe: PixelPipe) -> usize {
    let w = meta.width as usize;
    let h = meta.height as usize;
    match pipe {
        PixelPipe::Bgra | PixelPipe::StraightBgra => w * h * 4,
        PixelPipe::Yuv420p => w * h + 2 * w.div_ceil(2) * h.div_ceil(2),
    }
}

pub fn validate_range(range: Option<(u32, u32)>, total_frames: u32) -> Result<Range<u32>> {
    let (a, b) = range.unwrap_or((0, total_frames));
    if a >= b {
        bail!("invalid frame range {a}..{b}: start must be less than end");
    }
    if b > total_frames {
        bail!("invalid frame range {a}..{b}: end exceeds scene frame count ({total_frames})");
    }
    Ok(a..b)
}

/// Fails unless x264's yuv420p can encode the scene's size: it needs an even width and height.
/// That's mp4 unless lossless, `gve render`'s default; the other formats take any size.
pub fn check_even_size(meta: Meta) -> Result<()> {
    let fix: Vec<String> = [("width", meta.width), ("height", meta.height)]
        .into_iter()
        .filter(|(_, n)| n % 2 == 1)
        .map(|(side, n)| format!("{side}: {}", (n - 1).max(2)))
        .collect();
    ensure!(
        fix.is_empty(),
        "mp4 needs an even width and height, not {}x{}: set meta's {}, or render with --format \
         png-seq, mov-prores4444, webm-vp9-alpha or gif",
        meta.width,
        meta.height,
        fix.join(", ")
    );
    Ok(())
}

/// The project folder: the scene file's folder. Asset paths and `fonts/` are relative to it.
pub fn project_dir(scene_path: &str) -> &Path {
    match Path::new(scene_path).parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    }
}

/// Every frame's audio nodes, like an export collects them.
pub fn audio_events(scene_path: &Path) -> Result<(Meta, Vec<AudioEvent>)> {
    let scene = Scene::load(scene_path)?;
    let project = project_dir(&scene_path.to_string_lossy()).to_path_buf();
    let mut events = Vec::new();
    for index in 0..scene.meta.total_frames() {
        let tree = scene.frame(f64::from(index) / scene.meta.fps)?;
        media::collect_audio(&tree, index, &project, &mut events)?;
    }
    Ok((scene.meta, events))
}

/// Measures the audio `render_video` would mix, without drawing anything: its loudness and how
/// many dB it goes over full scale. No loudness without audio nodes.
pub fn scene_loudness(scene_path: &Path) -> Result<(Meta, Option<(Loudness, f64)>)> {
    let (meta, events) = audio_events(scene_path)?;
    if events.is_empty() {
        return Ok((meta, None));
    }
    let wav = std::env::temp_dir().join(format!("gve-probe-{}.wav", std::process::id()));
    let duration = f64::from(meta.total_frames()) / meta.fps;
    let result = media::mix(&events, meta.fps, duration, &wav)
        .and_then(|over| Ok((media::loudness(&wav, None)?, over)));
    let _ = fs::remove_file(&wav);
    Ok((meta, Some(result?)))
}

/// Renders `range` (or all frames if `None`) on a single headless renderer and streams converted
/// frames asynchronously to ffmpeg or a raw file/stdout.
pub fn render_video(
    scene_path: &str,
    range: Option<(u32, u32)>,
    out: &str,
    config: RenderConfig,
) -> Result<Timings> {
    let scene = Scene::load(scene_path)?;
    let meta = scene.meta;
    let draft = config.quality == Quality::Draft;
    let blur = MotionBlur::choose(meta.motion_blur.filter(|_| !draft), config.blur)?;
    let frames = validate_range(range, meta.total_frames())?;
    config.format.check_output(out)?;
    let audio_problem = config.format.audio_problem(out);
    let pipe = config.pixel_pipe();
    if pipe == PixelPipe::Yuv420p {
        check_even_size(meta)?;
    }

    let project = project_dir(scene_path);
    let mut renderer = Renderer::new(meta, project, config.format.transparent())?;
    // The video as it's written: a draft's is smaller, with fewer frames.
    let mut video = meta;
    if draft {
        let scale = (DRAFT_SIDE / meta.width.min(meta.height) as f32).min(1.);
        renderer.set_scale(scale);
        let [width, height] =
            [meta.width, meta.height].map(|side| (side as f32 * scale).round() as u32);
        (video.width, video.height) = pipe.frame_size(width, height);
        // The GPU converts blocks of 8x2 pixels; a portrait draft is 540 wide.
        renderer.packs_yuv &= width.is_multiple_of(8) && height.is_multiple_of(2);
        video.fps = meta.fps.min(match renderer.software {
            true => DRAFT_FPS_SOFTWARE,
            false => DRAFT_FPS,
        });
        // Clips are decoded no larger than they're drawn.
        let canvas = size(video.width as f32, video.height as f32);
        renderer
            .cx
            .update(|cx| cx.global_mut::<Assets>().set_canvas(canvas));
    }
    // How far apart the frames drawn are, in the scene's frames.
    let step = meta.fps / video.fps;
    let buf_len = frame_byte_len(video, pipe);

    let (free_tx, free_rx) = mpsc::channel::<Vec<u8>>();
    for _ in 0..WRITE_QUEUE_BUFFERS {
        let _ = free_tx.send(vec![0u8; buf_len]);
    }
    let (done_tx, done_rx) = mpsc::channel::<WriterMsg>();

    let (out_path, start) = (out.to_owned(), frames.start);
    let (vendor, software) = (renderer.vendor, renderer.software);
    let writer_handle = thread::Builder::new()
        .name("gve-writer".into())
        .spawn(move || -> Result<(Duration, Option<String>)> {
            // Found out here, while the first frames draw.
            let gpu_encoder = config
                .gpu_encoder(vendor)
                .filter(|args| encodes(args, video));
            let encoder = gpu_encoder.as_deref();
            let mut sink = FrameSink::open(video, config, &out_path, start, software, encoder)?;
            let mut pipe_write = Duration::ZERO;
            let mut last = Vec::new();
            while let Ok(msg) = done_rx.recv() {
                match msg {
                    WriterMsg::Frame(buf) => {
                        let _ = free_tx.send(std::mem::replace(&mut last, buf));
                    }
                    WriterMsg::Repeat => {}
                    WriterMsg::Finish(soundtrack) => {
                        sink.finish(soundtrack)?;
                        return Ok((pipe_write, gpu_encoder));
                    }
                }
                let t0 = Instant::now();
                if let Err(err) = sink.write_frame(&last) {
                    sink.abort();
                    return Err(err);
                }
                pipe_write += t0.elapsed();
            }
            sink.abort();
            Ok((pipe_write, gpu_encoder))
        })
        .context("spawning writer thread")?;

    let render_result: Result<()> = (|| {
        let mut events = Vec::new();
        let mut soundtrack = None;
        // The buffer of the frame the GPU is drawing while this thread prepares the next one,
        // read back once the next frame is submitted (or before a motion-blurred one is drawn).
        let mut in_flight: Option<Vec<u8>> = None;
        // Reads the submitted frame back into `buf` and sends it; false once the writer exited.
        let send_submitted = |renderer: &mut Renderer, mut buf: Vec<u8>| -> Result<bool> {
            renderer.read_submitted(pipe, &mut buf)?;
            Ok(done_tx.send(WriterMsg::Frame(buf)).is_ok())
        };
        // The buffer a repeated frame didn't need.
        let mut spare = None;
        let count = (f64::from(frames.end - frames.start) / step - 1e-6).ceil() as u32;
        for offset in (0..count).map(|i| f64::from(i) * step) {
            let Some(mut buf) = spare.take().or_else(|| free_rx.recv().ok()) else {
                // Writer exited early (likely a pipe error); break so we surface its error.
                break;
            };
            let start = Instant::now();
            let exposure = exposure(&scene, (f64::from(frames.start) + offset) / meta.fps, blur)?;
            // The first subframe is at the frame's time.
            media::collect_audio(&exposure[0].0, offset as u32, project, &mut events)?;
            renderer.timings.js += start.elapsed();
            let mut sent = true;
            match <[_; 1]>::try_from(exposure) {
                Ok([(tree, _)]) if renderer.repeats(&tree) => {
                    renderer.timings.frames += 1;
                    if let Some(previous) = in_flight.take() {
                        sent = send_submitted(&mut renderer, previous)?;
                    }
                    sent = sent && done_tx.send(WriterMsg::Repeat).is_ok();
                    spare = Some(buf);
                }
                Ok([(tree, _)]) => {
                    renderer.submit_frame(tree, pipe)?;
                    if let Some(previous) = in_flight.replace(buf) {
                        sent = send_submitted(&mut renderer, previous)?;
                    }
                }
                // Motion blur's subframes are drawn and summed serially.
                Err(runs) => {
                    if let Some(previous) = in_flight.take() {
                        sent = send_submitted(&mut renderer, previous)?;
                    }
                    renderer.render_frame_into(runs, pipe, &mut buf)?;
                    sent = sent && done_tx.send(WriterMsg::Frame(buf)).is_ok();
                }
            }
            // Fail as soon as the scene turns out to have audio the output can't hold.
            if let (Some(problem), Some(first)) = (&audio_problem, events.first()) {
                bail!(
                    "{problem} (the scene's audio starts at frame {}: {})",
                    frames.start + first.frame,
                    first.src.display()
                );
            }
            if soundtrack.is_none() && !events.is_empty() && config.format.has_audio() {
                // Can hold audio (checked above), so it's a file with a temp.
                if let Some(temp) = temp_output_path(Path::new(out)) {
                    soundtrack = Some(Soundtrack::spawn(scene_path, frames.clone(), &temp)?);
                }
            }
            if !sent {
                break;
            }
        }
        if let Some(last) = in_flight.take() {
            send_submitted(&mut renderer, last)?;
        }
        if !events.is_empty() && !config.format.has_audio() {
            eprintln!("warning: this format has no audio; the scene's audio is left out");
        }
        let _ = done_tx.send(WriterMsg::Finish(soundtrack));
        Ok(())
    })();

    drop(done_tx);
    let writer_res = writer_handle
        .join()
        .map_err(|_| anyhow!("writer thread panicked"))?;

    render_result?;
    (renderer.timings.pipe_write, renderer.timings.gpu_encoder) = writer_res?;
    renderer.timings.size = (video.width, video.height);
    renderer.timings.fps = video.fps;
    renderer.timings.svg = renderer.cx.update(|cx| cx.global::<Assets>().svg_stats);
    Ok(renderer.timings)
}

fn copy_bgra_unpadded(
    src: &[u8],
    width: u32,
    height: u32,
    src_stride: u32,
    is_rgba: bool,
    dst: &mut Vec<u8>,
) {
    let row_bytes = (width as usize) * 4;
    let total = row_bytes * (height as usize);
    dst.resize(total, 0);
    let stride = src_stride as usize;
    if stride == row_bytes {
        dst.copy_from_slice(&src[..total]);
    } else {
        for (y, dst_row) in dst.chunks_exact_mut(row_bytes).enumerate() {
            let src_start = y * stride;
            dst_row.copy_from_slice(&src[src_start..src_start + row_bytes]);
        }
    }
    if is_rgba {
        for px in dst.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
    }
}

/// Premultiplied BGRA to straight alpha, in place, rounding to the nearest value.
fn unpremultiply(bgra: &mut [u8]) {
    for pixel in bgra.chunks_exact_mut(4) {
        let a = u32::from(pixel[3]);
        if a != 0 && a != 255 {
            for c in &mut pixel[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

/// An sRGB byte in linear light, 0 to 65535: fine enough that every byte gets its own value.
static TO_LINEAR: LazyLock<[u16; 256]> = LazyLock::new(|| {
    std::array::from_fn(|c| {
        let c = c as f64 / 255.;
        let linear = match c <= 0.04045 {
            true => c / 12.92,
            false => ((c + 0.055) / 1.055).powf(2.4),
        };
        (linear * 65535.).round() as u16
    })
});

/// Linear light, 0 to 65535, to the nearest sRGB byte. Inverts `TO_LINEAR` exactly.
static TO_SRGB: LazyLock<Box<[u8; 65536]>> = LazyLock::new(|| {
    Box::new(std::array::from_fn(|v| {
        let v = v as f64 / 65535.;
        let c = match v <= 0.0031308 {
            true => v * 12.92,
            false => 1.055 * v.powf(1. / 2.4) - 0.055,
        };
        (c * 255.).round() as u8
    }))
});

/// Pixels per block that `Accumulator` compares at once.
const BLOCK: usize = 8;

/// Motion blur's running sums of subframes, in linear light weighted by alpha, so translucent
/// subframes count by how much they cover. Most pixels don't move between subframes: only
/// blocks that differ from the first subframe are summed.
#[derive(Default)]
struct Accumulator {
    width: usize,
    height: usize,
    is_rgba: bool,
    /// A transparent render's frames: premultiplied alpha. Otherwise they're opaque.
    premultiplied: bool,
    /// The first subframe, unpadded, as read back.
    first: Vec<u8>,
    /// The total weight added so far.
    weight: u32,
    /// Per block of each row: whether it differed from `first` yet, so `sums` holds it.
    moved: Vec<bool>,
    /// Per pixel: B, G, R in linear light × alpha × weight, then alpha × weight.
    sums: Vec<[u32; 4]>,
    /// The mean, straight BGRA.
    mean: Vec<u8>,
}

impl Accumulator {
    /// Starts a frame with its first subframe.
    fn start(&mut self, src: &[u8], (width, height, stride): (u32, u32, u32), is_rgba: bool) {
        (self.width, self.height) = (width as usize, height as usize);
        self.is_rgba = is_rgba;
        copy_bgra_unpadded(src, width, height, stride, false, &mut self.first);
        self.moved.clear();
        self.moved
            .resize(self.height * self.width.div_ceil(BLOCK), false);
        self.sums.resize(self.width * self.height, [0; 4]);
    }

    /// Adds a subframe `weight` times; the first one starts the frame.
    fn add(
        &mut self,
        src: &[u8],
        size: (u32, u32, u32),
        is_rgba: bool,
        premultiplied: bool,
        weight: u32,
    ) {
        if self.weight == 0 {
            self.start(src, size, is_rgba);
            (self.premultiplied, self.weight) = (premultiplied, weight);
            return;
        }
        let row_len = self.width * 4;
        let rows = src
            .chunks(size.2 as usize)
            .zip(self.first.chunks_exact(row_len));
        let rows = rows.zip(self.sums.chunks_exact_mut(self.width));
        let rows = rows.zip(self.moved.chunks_exact_mut(self.width.div_ceil(BLOCK)));
        for (((src, first), sums), moved) in rows {
            let blocks = src[..row_len]
                .chunks(BLOCK * 4)
                .zip(first.chunks(BLOCK * 4));
            let blocks = blocks.zip(sums.chunks_mut(BLOCK)).zip(moved);
            for (((src, first), sums), moved) in blocks {
                if !*moved {
                    if same_bytes(src, first) {
                        continue;
                    }
                    // The earlier subframes were all `first` here.
                    *moved = true;
                    sums.fill([0; 4]);
                    sum_into(sums, first, self.weight, is_rgba, self.premultiplied);
                }
                sum_into(sums, src, weight, is_rgba, self.premultiplied);
            }
        }
        self.weight += weight;
    }

    /// The frame: the mean of the subframes added since the last one, as straight BGRA. Where
    /// they were all the same, it's their bytes exactly.
    fn finish(&mut self) -> &[u8] {
        let (w, h) = (self.width as u32, self.height as u32);
        copy_bgra_unpadded(&self.first, w, h, w * 4, self.is_rgba, &mut self.mean);
        if self.premultiplied {
            unpremultiply(&mut self.mean);
        }
        let srgb = &**TO_SRGB;
        let per_sample = 1. / self.weight as f32;
        // Opaque frames share one total weight: divide once.
        let (mut weight, mut per_weight) = (0, 0.);
        let rows = self
            .sums
            .chunks_exact(self.width)
            .zip(self.mean.chunks_exact_mut(self.width * 4));
        let rows = rows.zip(self.moved.chunks_exact(self.width.div_ceil(BLOCK)));
        let blocks = rows.flat_map(|((sums, out), moved)| {
            sums.chunks(BLOCK).zip(out.chunks_mut(BLOCK * 4)).zip(moved)
        });
        for ((sums, out), _) in blocks.filter(|(_, moved)| **moved) {
            for (&[b, g, r, a], out) in sums.iter().zip(out.as_chunks_mut::<4>().0) {
                if a == 0 {
                    *out = [0; 4];
                    continue;
                }
                if a != weight {
                    (weight, per_weight) = (a, 1. / a as f32);
                }
                // f32 is exact enough: the rounded quotient is the linear value when all were
                // equal. It's at most 65535; the mask only spares the bounds check. (`as i32`
                // converts in one instruction; `as usize` takes several.)
                let srgb =
                    |sum: u32| srgb[(sum as f32 * per_weight + 0.5) as i32 as usize & 0xffff];
                *out = [
                    srgb(b),
                    srgb(g),
                    srgb(r),
                    (a as f32 * per_sample + 0.5) as i32 as u8,
                ];
            }
        }
        self.weight = 0;
        &self.mean
    }
}

fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    // A whole block compares as an array, inline, several times faster than as a slice.
    match (
        <&[u8; BLOCK * 4]>::try_from(a),
        <&[u8; BLOCK * 4]>::try_from(b),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Adds `pixels` (BGRA, or RGBA when `is_rgba`) `weight` times to `sums`.
fn sum_into(sums: &mut [[u32; 4]], pixels: &[u8], weight: u32, is_rgba: bool, premultiplied: bool) {
    let (ri, bi) = if is_rgba { (0, 2) } else { (2, 0) };
    let lin = &*TO_LINEAR;
    let pixels = pixels.as_chunks::<4>().0.iter().zip(sums);
    if !premultiplied {
        let w = 255 * weight;
        for (px, sum) in pixels {
            sum[0] += u32::from(lin[usize::from(px[bi])]) * w;
            sum[1] += u32::from(lin[usize::from(px[1])]) * w;
            sum[2] += u32::from(lin[usize::from(px[ri])]) * w;
            sum[3] += w;
        }
        return;
    }
    for (px, sum) in pixels {
        let a = u32::from(px[3]);
        if a == 0 {
            continue;
        }
        // Straight color, rounded like `unpremultiply`.
        let straight = |c: u8| match a {
            255 => usize::from(c),
            _ => ((u32::from(c) * 255 + a / 2) / a).min(255) as usize,
        };
        let w = a * weight;
        sum[0] += u32::from(lin[straight(px[bi])]) * w;
        sum[1] += u32::from(lin[straight(px[1])]) * w;
        sum[2] += u32::from(lin[straight(px[ri])]) * w;
        sum[3] += w;
    }
}

/// Converts BGRA (or RGBA when `is_rgba`) directly to ITU-R BT.709 limited-range YUV420p.
/// Matches the BT.709 `tv`-range tags written to the H.264 / MP4 output.
pub fn bgra_to_yuv420p(
    src: &[u8],
    width: u32,
    height: u32,
    src_stride: u32,
    is_rgba: bool,
    dst: &mut Vec<u8>,
) {
    let w = width as usize;
    let h = height as usize;
    let stride = src_stride as usize;
    let cw = w.div_ceil(2);
    let ch = h.div_ceil(2);
    let y_len = w * h;
    let uv_len = cw * ch;
    dst.resize(y_len + 2 * uv_len, 0);
    let (y_plane, uv_planes) = dst.split_at_mut(y_len);
    let (u_plane, v_plane) = uv_planes.split_at_mut(uv_len);

    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 availability checked dynamically above.
        unsafe {
            bgra_to_yuv420p_avx2(src, w, h, stride, is_rgba, y_plane, u_plane, v_plane);
        }
        return;
    }

    // Odd sizes can't be encoded as yuv420p anyway, so they keep the scalar path.
    #[cfg(target_arch = "aarch64")]
    if w >= 16 && w.is_multiple_of(2) && h.is_multiple_of(2) {
        // SAFETY: NEON is part of every aarch64 target.
        unsafe { bgra_to_yuv420p_neon(src, w, h, stride, is_rgba, y_plane, u_plane, v_plane) };
        return;
    }

    bgra_to_yuv420p_scalar(src, w, h, stride, is_rgba, y_plane, u_plane, v_plane);
}

/// The scalar path's integer math, 16 pixels of two rows at a time. Needs an even `w >= 16` and
/// an even `h`. A width that isn't a multiple of 16 ends with a block overlapping the one before:
/// it writes the same values again, so no scalar tail is needed.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[allow(clippy::too_many_arguments)]
fn bgra_to_yuv420p_neon(
    src: &[u8],
    w: usize,
    h: usize,
    stride: usize,
    is_rgba: bool,
    y_plane: &mut [u8],
    u_plane: &mut [u8],
    v_plane: &mut [u8],
) {
    use std::arch::aarch64::*;

    let (ri, bi) = if is_rgba { (0, 2) } else { (2, 0) };
    let cw = w / 2;

    // 16 pixels' R, G, B, deinterleaved. Slicing bounds-checks the 64 bytes `vld4q_u8` reads.
    let load = |row: &[u8]| {
        // SAFETY: `row` is 64 bytes.
        let px = unsafe { vld4q_u8(row[..64].as_ptr()) };
        let c = [px.0, px.1, px.2];
        (c[ri], c[1], c[bi])
    };
    // Y = ((47R + 157G + 16B + 128) >> 8) + 16, exact in u16 (max 56228).
    let luma = |r: uint8x8_t, g: uint8x8_t, b: uint8x8_t| {
        let acc = vmlal_u8(
            vmlal_u8(vmull_u8(r, vdup_n_u8(47)), g, vdup_n_u8(157)),
            b,
            vdup_n_u8(16),
        );
        vadd_u8(
            vshrn_n_u16::<8>(vaddq_u16(acc, vdupq_n_u16(128))),
            vdup_n_u8(16),
        )
    };
    let luma16 = |(r, g, b): (uint8x16_t, uint8x16_t, uint8x16_t)| {
        vcombine_u8(
            luma(vget_low_u8(r), vget_low_u8(g), vget_low_u8(b)),
            luma(vget_high_u8(r), vget_high_u8(g), vget_high_u8(b)),
        )
    };
    // Rounded 2x2 mean, (sum + 2) >> 2, as i16.
    let mean = |a: uint8x16_t, b: uint8x16_t| {
        vreinterpretq_s16_u16(vrshrq_n_u16::<2>(vpadalq_u8(vpaddlq_u8(a), b)))
    };
    // ((kr*R + kg*G + kb*B + 128) >> 8) + 128; the sum fits i16, and `>>` is arithmetic as in
    // the scalar i32 math.
    let chroma = |r: int16x8_t, g: int16x8_t, b: int16x8_t, [kr, kg, kb]: [i16; 3]| {
        let acc = vmlaq_n_s16(
            vmlaq_n_s16(vmlaq_n_s16(vdupq_n_s16(128), r, kr), g, kg),
            b,
            kb,
        );
        vmovn_u16(vreinterpretq_u16_s16(vaddq_s16(
            vshrq_n_s16::<8>(acc),
            vdupq_n_s16(128),
        )))
    };

    for row in (0..h).step_by(2) {
        let s0 = &src[row * stride..row * stride + w * 4];
        let s1 = &src[(row + 1) * stride..(row + 1) * stride + w * 4];
        let (y0, y1) = y_plane[row * w..(row + 2) * w].split_at_mut(w);
        let u_row = &mut u_plane[(row / 2) * cw..(row / 2 + 1) * cw];
        let v_row = &mut v_plane[(row / 2) * cw..(row / 2 + 1) * cw];
        for col in (0..w).step_by(16).map(|col| col.min(w - 16)) {
            let p0 = load(&s0[col * 4..]);
            let p1 = load(&s1[col * 4..]);
            // SAFETY: each store's slice is exactly as long as what it writes.
            unsafe {
                vst1q_u8(y0[col..col + 16].as_mut_ptr(), luma16(p0));
                vst1q_u8(y1[col..col + 16].as_mut_ptr(), luma16(p1));
            }
            let (r, g, b) = (mean(p0.0, p1.0), mean(p0.1, p1.1), mean(p0.2, p1.2));
            let c = col / 2;
            unsafe {
                vst1_u8(
                    u_row[c..c + 8].as_mut_ptr(),
                    chroma(r, g, b, [-26, -86, 112]),
                );
                vst1_u8(
                    v_row[c..c + 8].as_mut_ptr(),
                    chroma(r, g, b, [112, -102, -10]),
                );
            }
        }
    }
}

// ITU-R BT.709 limited-range (Kr=0.2126, Kg=0.7152, Kb=0.0722) /256 integer matrix:
//   Y = (( 47*R + 157*G +  16*B + 128) >> 8) + 16   (sum = 220 -> [16, 235], max = 56228 <= u16::MAX)
//   U = ((-26*R -  86*G + 112*B + 128) >> 8) + 128  (sum =   0 -> [16, 240], [-28432, 28688] in i16)
//   V = ((112*R - 102*G -  10*B + 128) >> 8) + 128  (sum =   0 -> [16, 240], [-28432, 28688] in i16)
#[inline(always)]
fn rgb_to_y(r: i32, g: i32, b: i32) -> u8 {
    (((47 * r + 157 * g + 16 * b + 128) >> 8) + 16) as u8
}

#[inline(always)]
fn rgb_to_uv(r: i32, g: i32, b: i32) -> (u8, u8) {
    let u = (((-26 * r - 86 * g + 112 * b + 128) >> 8) + 128) as u8;
    let v = (((112 * r - 102 * g - 10 * b + 128) >> 8) + 128) as u8;
    (u, v)
}

fn bgra_to_yuv420p_scalar(
    src: &[u8],
    w: usize,
    h: usize,
    stride: usize,
    is_rgba: bool,
    y_plane: &mut [u8],
    u_plane: &mut [u8],
    v_plane: &mut [u8],
) {
    let (ri, bi) = if is_rgba { (0, 2) } else { (2, 0) };
    let cw = w.div_ceil(2);
    let even_h = h & !1;
    let even_w = w & !1;

    for row in (0..even_h).step_by(2) {
        let s0 = &src[row * stride..row * stride + w * 4];
        let s1 = &src[(row + 1) * stride..(row + 1) * stride + w * 4];
        let (y0, y1) = y_plane[row * w..(row + 2) * w].split_at_mut(w);
        let u_row = &mut u_plane[(row / 2) * cw..(row / 2 + 1) * cw];
        let v_row = &mut v_plane[(row / 2) * cw..(row / 2 + 1) * cw];

        for col in (0..even_w).step_by(2) {
            let o0 = col * 4;
            let o1 = o0 + 4;
            let (r00, g00, b00) = (s0[o0 + ri] as i32, s0[o0 + 1] as i32, s0[o0 + bi] as i32);
            let (r01, g01, b01) = (s0[o1 + ri] as i32, s0[o1 + 1] as i32, s0[o1 + bi] as i32);
            let (r10, g10, b10) = (s1[o0 + ri] as i32, s1[o0 + 1] as i32, s1[o0 + bi] as i32);
            let (r11, g11, b11) = (s1[o1 + ri] as i32, s1[o1 + 1] as i32, s1[o1 + bi] as i32);

            y0[col] = rgb_to_y(r00, g00, b00);
            y0[col + 1] = rgb_to_y(r01, g01, b01);
            y1[col] = rgb_to_y(r10, g10, b10);
            y1[col + 1] = rgb_to_y(r11, g11, b11);

            let ra = (r00 + r01 + r10 + r11 + 2) >> 2;
            let ga = (g00 + g01 + g10 + g11 + 2) >> 2;
            let ba = (b00 + b01 + b10 + b11 + 2) >> 2;
            let (u, v) = rgb_to_uv(ra, ga, ba);
            u_row[col / 2] = u;
            v_row[col / 2] = v;
        }

        if w > even_w {
            let col = even_w;
            let o = col * 4;
            let (r0, g0, b0) = (s0[o + ri] as i32, s0[o + 1] as i32, s0[o + bi] as i32);
            let (r1, g1, b1) = (s1[o + ri] as i32, s1[o + 1] as i32, s1[o + bi] as i32);
            y0[col] = rgb_to_y(r0, g0, b0);
            y1[col] = rgb_to_y(r1, g1, b1);
            let (u, v) = rgb_to_uv((r0 + r1 + 1) >> 1, (g0 + g1 + 1) >> 1, (b0 + b1 + 1) >> 1);
            u_row[col / 2] = u;
            v_row[col / 2] = v;
        }
    }

    if h > even_h {
        let row = even_h;
        let s0 = &src[row * stride..row * stride + w * 4];
        let y0 = &mut y_plane[row * w..(row + 1) * w];
        let u_row = &mut u_plane[(row / 2) * cw..(row / 2 + 1) * cw];
        let v_row = &mut v_plane[(row / 2) * cw..(row / 2 + 1) * cw];
        for col in (0..even_w).step_by(2) {
            let o0 = col * 4;
            let o1 = o0 + 4;
            let (r0, g0, b0) = (s0[o0 + ri] as i32, s0[o0 + 1] as i32, s0[o0 + bi] as i32);
            let (r1, g1, b1) = (s0[o1 + ri] as i32, s0[o1 + 1] as i32, s0[o1 + bi] as i32);
            y0[col] = rgb_to_y(r0, g0, b0);
            y0[col + 1] = rgb_to_y(r1, g1, b1);
            let (u, v) = rgb_to_uv((r0 + r1 + 1) >> 1, (g0 + g1 + 1) >> 1, (b0 + b1 + 1) >> 1);
            u_row[col / 2] = u;
            v_row[col / 2] = v;
        }
        if w > even_w {
            let col = even_w;
            let o = col * 4;
            let (r, g, b) = (s0[o + ri] as i32, s0[o + 1] as i32, s0[o + bi] as i32);
            y0[col] = rgb_to_y(r, g, b);
            let (u, v) = rgb_to_uv(r, g, b);
            u_row[col / 2] = u;
            v_row[col / 2] = v;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn bgra_to_yuv420p_avx2(
    src: &[u8],
    w: usize,
    h: usize,
    stride: usize,
    is_rgba: bool,
    y_plane: &mut [u8],
    u_plane: &mut [u8],
    v_plane: &mut [u8],
) {
    use std::arch::x86_64::*;

    #[target_feature(enable = "avx2")]
    unsafe fn channel_mask_lo(c: i8) -> __m256i {
        _mm256_setr_epi8(
            c, -1, c + 4, -1, c + 8, -1, c + 12, -1, -1, -1, -1, -1, -1, -1, -1, -1, //
            c, -1, c + 4, -1, c + 8, -1, c + 12, -1, -1, -1, -1, -1, -1, -1, -1, -1,
        )
    }

    #[target_feature(enable = "avx2")]
    unsafe fn channel_mask_hi(c: i8) -> __m256i {
        _mm256_setr_epi8(
            -1, -1, -1, -1, -1, -1, -1, -1, c, -1, c + 4, -1, c + 8, -1, c + 12, -1, //
            -1, -1, -1, -1, -1, -1, -1, -1, c, -1, c + 4, -1, c + 8, -1, c + 12, -1,
        )
    }

    let (r_off, b_off): (i8, i8) = if is_rgba { (0, 2) } else { (2, 0) };
    let (ri, bi) = if is_rgba { (0usize, 2usize) } else { (2, 0) };

    let shuf_r_lo = unsafe { channel_mask_lo(r_off) };
    let shuf_r_hi = unsafe { channel_mask_hi(r_off) };
    let shuf_g_lo = unsafe { channel_mask_lo(1) };
    let shuf_g_hi = unsafe { channel_mask_hi(1) };
    let shuf_b_lo = unsafe { channel_mask_lo(b_off) };
    let shuf_b_hi = unsafe { channel_mask_hi(b_off) };

    let c_yr = _mm256_set1_epi16(47);
    let c_yg = _mm256_set1_epi16(157);
    let c_yb = _mm256_set1_epi16(16);
    let c_128_256 = _mm256_set1_epi16(128);
    let c_16_256 = _mm256_set1_epi16(16);

    let c_ur = _mm_set1_epi16(-26);
    let c_ug = _mm_set1_epi16(-86);
    let c_ub = _mm_set1_epi16(112);
    let c_vr = _mm_set1_epi16(112);
    let c_vg = _mm_set1_epi16(-102);
    let c_vb = _mm_set1_epi16(-10);
    let c_128_128 = _mm_set1_epi16(128);
    let c_2_128 = _mm_set1_epi16(2);

    let cw = w.div_ceil(2);
    let even_h = h & !1;
    let simd_w = w & !15;
    let even_w = w & !1;

    #[target_feature(enable = "avx2")]
    unsafe fn load_16_rgb(
        ptr: *const u8,
        shuf_r_lo: __m256i,
        shuf_r_hi: __m256i,
        shuf_g_lo: __m256i,
        shuf_g_hi: __m256i,
        shuf_b_lo: __m256i,
        shuf_b_hi: __m256i,
    ) -> (__m256i, __m256i, __m256i) {
        unsafe {
            let p0 = _mm256_loadu_si256(ptr as *const __m256i);
            let p1 = _mm256_loadu_si256(ptr.add(32) as *const __m256i);
            let r = _mm256_or_si256(
                _mm256_shuffle_epi8(p0, shuf_r_lo),
                _mm256_shuffle_epi8(p1, shuf_r_hi),
            );
            let g = _mm256_or_si256(
                _mm256_shuffle_epi8(p0, shuf_g_lo),
                _mm256_shuffle_epi8(p1, shuf_g_hi),
            );
            let b = _mm256_or_si256(
                _mm256_shuffle_epi8(p0, shuf_b_lo),
                _mm256_shuffle_epi8(p1, shuf_b_hi),
            );
            (r, g, b)
        }
    }

    #[target_feature(enable = "avx2")]
    unsafe fn store_16_y(
        r: __m256i,
        g: __m256i,
        b: __m256i,
        c_yr: __m256i,
        c_yg: __m256i,
        c_yb: __m256i,
        c_128: __m256i,
        c_16: __m256i,
        dst: *mut u8,
    ) {
        unsafe {
            // Max sum = (47+157+16)*255 + 128 = 56228 <= 65535 (exact in u16).
            let y = _mm256_add_epi16(
                _mm256_add_epi16(_mm256_mullo_epi16(r, c_yr), _mm256_mullo_epi16(g, c_yg)),
                _mm256_add_epi16(_mm256_mullo_epi16(b, c_yb), c_128),
            );
            let y = _mm256_add_epi16(_mm256_srli_epi16(y, 8), c_16);
            let y_ord = _mm256_permute4x64_epi64(y, 0xD8);
            let packed = _mm_packus_epi16(
                _mm256_castsi256_si128(y_ord),
                _mm256_extracti128_si256(y_ord, 1),
            );
            _mm_storeu_si128(dst as *mut __m128i, packed);
        }
    }

    #[target_feature(enable = "avx2")]
    unsafe fn avg_2x2(row0: __m256i, row1: __m256i, c_2: __m128i) -> __m128i {
        let v_sum = _mm256_add_epi16(row0, row1);
        let h_sum = _mm256_hadd_epi16(v_sum, v_sum);
        let lo = _mm256_castsi256_si128(h_sum);
        let hi = _mm256_extracti128_si256(h_sum, 1);
        let ordered = _mm_shuffle_epi32(_mm_unpacklo_epi64(lo, hi), 0xD8);
        _mm_srli_epi16(_mm_add_epi16(ordered, c_2), 2)
    }

    for row in (0..even_h).step_by(2) {
        let mut col = 0;
        unsafe {
            let s0_base = src.as_ptr().add(row * stride);
            let s1_base = src.as_ptr().add((row + 1) * stride);
            let y0_base = y_plane.as_mut_ptr().add(row * w);
            let y1_base = y_plane.as_mut_ptr().add((row + 1) * w);
            let u_base = u_plane.as_mut_ptr().add((row / 2) * cw);
            let v_base = v_plane.as_mut_ptr().add((row / 2) * cw);

            while col < simd_w {
                let (r0, g0, b0) = load_16_rgb(
                    s0_base.add(col * 4),
                    shuf_r_lo,
                    shuf_r_hi,
                    shuf_g_lo,
                    shuf_g_hi,
                    shuf_b_lo,
                    shuf_b_hi,
                );
                let (r1, g1, b1) = load_16_rgb(
                    s1_base.add(col * 4),
                    shuf_r_lo,
                    shuf_r_hi,
                    shuf_g_lo,
                    shuf_g_hi,
                    shuf_b_lo,
                    shuf_b_hi,
                );

                store_16_y(
                    r0,
                    g0,
                    b0,
                    c_yr,
                    c_yg,
                    c_yb,
                    c_128_256,
                    c_16_256,
                    y0_base.add(col),
                );
                store_16_y(
                    r1,
                    g1,
                    b1,
                    c_yr,
                    c_yg,
                    c_yb,
                    c_128_256,
                    c_16_256,
                    y1_base.add(col),
                );

                let ra = avg_2x2(r0, r1, c_2_128);
                let ga = avg_2x2(g0, g1, c_2_128);
                let ba = avg_2x2(b0, b1, c_2_128);

                let u = _mm_add_epi16(
                    _mm_srai_epi16(
                        _mm_add_epi16(
                            _mm_add_epi16(_mm_mullo_epi16(ra, c_ur), _mm_mullo_epi16(ga, c_ug)),
                            _mm_add_epi16(_mm_mullo_epi16(ba, c_ub), c_128_128),
                        ),
                        8,
                    ),
                    c_128_128,
                );
                let v = _mm_add_epi16(
                    _mm_srai_epi16(
                        _mm_add_epi16(
                            _mm_add_epi16(_mm_mullo_epi16(ra, c_vr), _mm_mullo_epi16(ga, c_vg)),
                            _mm_add_epi16(_mm_mullo_epi16(ba, c_vb), c_128_128),
                        ),
                        8,
                    ),
                    c_128_128,
                );

                let uv = _mm_packus_epi16(u, v);
                let ccol = col / 2;
                _mm_storel_epi64(u_base.add(ccol) as *mut __m128i, uv);
                _mm_storel_epi64(v_base.add(ccol) as *mut __m128i, _mm_srli_si128(uv, 8));

                col += 16;
            }
        }

        // Scalar tail for widths not divisible by 16.
        let s0 = &src[row * stride..row * stride + w * 4];
        let s1 = &src[(row + 1) * stride..(row + 1) * stride + w * 4];
        let (y0, y1) = y_plane[row * w..(row + 2) * w].split_at_mut(w);
        let u_row = &mut u_plane[(row / 2) * cw..(row / 2 + 1) * cw];
        let v_row = &mut v_plane[(row / 2) * cw..(row / 2 + 1) * cw];
        while col < even_w {
            let o0 = col * 4;
            let o1 = o0 + 4;
            let (r00, g00, b00) = (s0[o0 + ri] as i32, s0[o0 + 1] as i32, s0[o0 + bi] as i32);
            let (r01, g01, b01) = (s0[o1 + ri] as i32, s0[o1 + 1] as i32, s0[o1 + bi] as i32);
            let (r10, g10, b10) = (s1[o0 + ri] as i32, s1[o0 + 1] as i32, s1[o0 + bi] as i32);
            let (r11, g11, b11) = (s1[o1 + ri] as i32, s1[o1 + 1] as i32, s1[o1 + bi] as i32);
            y0[col] = rgb_to_y(r00, g00, b00);
            y0[col + 1] = rgb_to_y(r01, g01, b01);
            y1[col] = rgb_to_y(r10, g10, b10);
            y1[col + 1] = rgb_to_y(r11, g11, b11);
            let (u, v) = rgb_to_uv(
                (r00 + r01 + r10 + r11 + 2) >> 2,
                (g00 + g01 + g10 + g11 + 2) >> 2,
                (b00 + b01 + b10 + b11 + 2) >> 2,
            );
            u_row[col / 2] = u;
            v_row[col / 2] = v;
            col += 2;
        }
        if w > even_w {
            let o = even_w * 4;
            let (r0, g0, b0) = (s0[o + ri] as i32, s0[o + 1] as i32, s0[o + bi] as i32);
            let (r1, g1, b1) = (s1[o + ri] as i32, s1[o + 1] as i32, s1[o + bi] as i32);
            y0[even_w] = rgb_to_y(r0, g0, b0);
            y1[even_w] = rgb_to_y(r1, g1, b1);
            let (u, v) = rgb_to_uv((r0 + r1 + 1) >> 1, (g0 + g1 + 1) >> 1, (b0 + b1 + 1) >> 1);
            u_row[even_w / 2] = u;
            v_row[even_w / 2] = v;
        }
    }

    if h > even_h {
        let row = even_h;
        let s0 = &src[row * stride..row * stride + w * 4];
        let y0 = &mut y_plane[row * w..(row + 1) * w];
        let u_row = &mut u_plane[(row / 2) * cw..(row / 2 + 1) * cw];
        let v_row = &mut v_plane[(row / 2) * cw..(row / 2 + 1) * cw];
        for col in (0..even_w).step_by(2) {
            let o0 = col * 4;
            let o1 = o0 + 4;
            let (r0, g0, b0) = (s0[o0 + ri] as i32, s0[o0 + 1] as i32, s0[o0 + bi] as i32);
            let (r1, g1, b1) = (s0[o1 + ri] as i32, s0[o1 + 1] as i32, s0[o1 + bi] as i32);
            y0[col] = rgb_to_y(r0, g0, b0);
            y0[col + 1] = rgb_to_y(r1, g1, b1);
            let (u, v) = rgb_to_uv((r0 + r1 + 1) >> 1, (g0 + g1 + 1) >> 1, (b0 + b1 + 1) >> 1);
            u_row[col / 2] = u;
            v_row[col / 2] = v;
        }
        if w > even_w {
            let o = even_w * 4;
            let (r, g, b) = (s0[o + ri] as i32, s0[o + 1] as i32, s0[o + bi] as i32);
            y0[even_w] = rgb_to_y(r, g, b);
            let (u, v) = rgb_to_uv(r, g, b);
            u_row[even_w / 2] = u;
            v_row[even_w / 2] = v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_to_yuv420p_matches_scalar_exact() {
        for (w, h, pad, is_rgba) in [
            (32u32, 8u32, 0u32, false),
            (32, 8, 64, true),
            (37, 9, 256, false),
            (19, 5, 16, true),
            // Even sizes take the NEON path on aarch64, here with a last block overlapping the
            // one before it (widths not a multiple of 16).
            (16, 2, 0, false),
            (40, 6, 12, false),
            (18, 4, 8, true),
        ] {
            let stride = (w * 4) + pad;
            let mut src = vec![0u8; (stride * h) as usize];
            let mut state = 0x1234_5678u32;
            for byte in &mut src {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                *byte = (state >> 24) as u8;
            }

            let mut actual = Vec::new();
            bgra_to_yuv420p(&src, w, h, stride, is_rgba, &mut actual);

            let cw = (w as usize).div_ceil(2);
            let ch = (h as usize).div_ceil(2);
            let y_len = (w as usize) * (h as usize);
            let uv_len = cw * ch;
            let mut expected = vec![0u8; y_len + 2 * uv_len];
            let (y, uv) = expected.split_at_mut(y_len);
            let (u, v) = uv.split_at_mut(uv_len);
            bgra_to_yuv420p_scalar(
                &src,
                w as usize,
                h as usize,
                stride as usize,
                is_rgba,
                y,
                u,
                v,
            );

            assert_eq!(
                actual, expected,
                "mismatch for {w}x{h} pad={pad} is_rgba={is_rgba}"
            );
        }
    }

    #[test]
    fn bgra_to_yuv420p_bt709_known_swatches() {
        let swatches = [
            ((0u8, 0u8, 0u8), (16u8, 128u8, 128u8)),
            ((255, 255, 255), (235, 128, 128)),
            ((128, 128, 128), (126, 128, 128)),
            ((32, 192, 64), (144, 88, 63)),
        ];
        for ((r, g, b), (ey, eu, ev)) in swatches {
            // 16x2 BGRA block exercises the AVX2 path as well as scalar fallback.
            let mut src = Vec::with_capacity(16 * 2 * 4);
            for _ in 0..32 {
                src.extend_from_slice(&[b, g, r, 255]);
            }
            let mut yuv = Vec::new();
            bgra_to_yuv420p(&src, 16, 2, 16 * 4, false, &mut yuv);
            assert!(yuv[..32].iter().all(|&y| y == ey), "Y mismatch for ({r},{g},{b})");
            assert!(yuv[32..40].iter().all(|&u| u == eu), "U mismatch for ({r},{g},{b})");
            assert!(yuv[40..48].iter().all(|&v| v == ev), "V mismatch for ({r},{g},{b})");
        }
    }

    /// Writes `source` as a fresh project's scene and loads it.
    fn scene(name: &str, source: &str) -> Scene {
        let root = std::env::temp_dir().join(format!("gve-render-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("scene.tsx"), source).unwrap();
        Scene::load(root.join("scene.tsx")).unwrap()
    }

    fn renderer(scene: &Scene) -> Renderer {
        Renderer::new(scene.meta, &std::env::temp_dir(), false).unwrap()
    }

    fn srgb(linear: f64) -> u8 {
        let c = match linear <= 0.0031308 {
            true => linear * 12.92,
            false => 1.055 * linear.powf(1. / 2.4) - 0.055,
        };
        (c * 255.).round() as u8
    }

    const META: &str = "export const meta = { width: 640, height: 360, fps: 30, duration: 2 }";

    /// A white box moving right at 300 px/s (10 px a frame), over a static card with text.
    const MOVING_BOX: &str = r#"
        export default function Video({ t }) {
          return <div class="size-full bg-black">
            <div class="absolute bg-white" style={{ left: 100 + 300 * t, top: 100, width: 100, height: 100 }} />
            <div class="absolute left-[400px] top-[240px] w-[200px] h-[100px] bg-[#3b82f6] text-white text-2xl">Static</div>
          </div>
        }"#;

    #[test]
    fn should_render_static_frames_unchanged_with_motion_blur() {
        let scene = scene(
            "static",
            &format!(
                r#"{META}
                export default function Video() {{
                  return <div class="size-full flex items-center justify-center gap-8 bg-slate-900 text-white">
                    <div class="text-6xl font-bold">Static</div>
                    <div class="size-40 rounded-2xl bg-emerald-400" style={{{{ opacity: 0.6, rotate: 12 }}}} />
                  </div>
                }}"#
            ),
        );
        let mut renderer = renderer(&scene);

        let sharp = renderer.render_frame(scene.frame(1.).unwrap()).unwrap();
        let exposure = exposure(&scene, 1., Some(MotionBlur::default())).unwrap();
        assert_eq!(exposure.len(), 1, "a static frame is drawn once");
        let blurred = renderer.render_exposure(exposure).unwrap();

        assert!(sharp.as_bytes() == blurred.as_bytes());
    }

    #[test]
    fn should_pick_a_gpu_encoder_by_itself_only_where_it_won() {
        let mp4 = RenderConfig {
            quality: Quality::Standard,
            preset: None,
            encoder: None,
            format: OutputFormat::Encoded(Format::Mp4),
            blur: None,
        };
        let draft = RenderConfig {
            quality: Quality::Draft,
            ..mp4
        };
        let asked = |config| RenderConfig {
            encoder: Some(Encoder::Gpu),
            ..config
        };
        let picks = |config: RenderConfig, vendor| config.gpu_encoder(vendor).is_some();
        let linux = cfg!(target_os = "linux");
        assert_eq!(picks(mp4, INTEL), linux);
        assert_eq!(picks(asked(draft), INTEL), linux);
        assert!(picks(asked(mp4), NVIDIA));
        for (config, vendor) in [
            (mp4, NVIDIA),
            (draft, INTEL),
            (RenderConfig { preset: Some("slow"), ..mp4 }, INTEL),
            (RenderConfig { encoder: Some(Encoder::Cpu), ..mp4 }, INTEL),
            (RenderConfig { format: OutputFormat::Raw, ..mp4 }, INTEL),
        ] {
            assert!(!picks(config, vendor), "{config:?} {vendor:#x}");
        }
    }

    #[test]
    fn should_tell_an_encoder_that_works_from_one_that_doesnt() {
        let meta = scene("encodes", &format!("{META}; export default () => null")).meta;
        assert!(encodes("-c:v libx264", meta));
        assert!(!encodes("-c:v no_such_encoder", meta));
        // One that's there but can't open.
        assert!(!encodes("-c:v libx264 -preset nonsense", meta));
    }

    #[test]
    fn should_convert_frames_on_the_gpu_exactly_as_on_the_cpu() {
        // Given every kind of color a gradient makes
        let source = format!(
            r#"{META}
            export default function Video() {{
              return <div class="absolute inset-0 bg-linear-to-r from-rose-500 via-lime-300 to-blue-700">
                <div class="absolute inset-0 bg-linear-to-b from-transparent to-black" />
              </div>
            }}"#
        );
        let scene = scene("gpu-yuv", &source);
        let frame = |on_gpu| {
            let mut renderer = Renderer::new(scene.meta, &std::env::temp_dir(), false).unwrap();
            renderer.packs_yuv = on_gpu;
            let mut planes = Vec::new();
            let exposure = exposure(&scene, 0., None).unwrap();
            renderer
                .render_frame_into(exposure, PixelPipe::Yuv420p, &mut planes)
                .unwrap();
            planes
        };
        // When the GPU converts it, software or not. Then no byte differs.
        assert!(frame(true) == frame(false));
    }

    #[test]
    fn should_blend_layers_with_their_backdrop_like_a_browser() {
        // Given 16 px cells on a transparent frame, each a backdrop with a blended layer over
        // it, and the CSS result as straight BGRA,
        let over = |backdrop: &str, layer: &str| {
            format!(
                r#"<div class="relative {backdrop}"><div class="absolute inset-0 {layer}" /></div>"#
            )
        };
        let cases = [
            // 1 - (1 - 0.25) × (1 - 0.5)
            (over("bg-[#404040]", "bg-[#808080] mix-blend-screen"), [160, 160, 160, 255]),
            // 0.25 × 0.5
            (over("bg-[#404040]", "bg-[#808080] mix-blend-multiply"), [32, 32, 32, 255]),
            // opacity mixes the blended result with the backdrop: (0.25 + 0.625) / 2
            (
                over("bg-[#404040]", "bg-[#808080] mix-blend-screen opacity-50"),
                [112, 112, 112, 255],
            ),
            // over a translucent backdrop, the layer shows where the backdrop doesn't:
            // 0.5 × 0.6 + 0.4 × screen(1, 0.5)
            (over("bg-white/40", "bg-[#808080] mix-blend-screen"), [179, 179, 179, 255]),
            // 0.5 × 0.6 + 0.4 × multiply(0, 0.5)
            (over("bg-black/40", "bg-[#808080] mix-blend-multiply"), [77, 77, 77, 255]),
            // where the layer is transparent, the backdrop is unchanged
            (
                r#"<div class="relative bg-white/40"><div class="absolute inset-0 mix-blend-multiply">
                  <div class="size-px bg-black" />
                </div></div>"#
                    .into(),
                [255, 255, 255, 102],
            ),
            // children composite normally in the group (0.5 × 0.6 + 0.4 = 0.7), which
            // multiplies once: 0.7 × 0.5, where each child multiplying would give 0.25
            (
                r#"<div class="relative bg-[#808080]"><div class="absolute inset-0 mix-blend-multiply">
                  <div class="absolute inset-0 bg-[#808080]" /><div class="absolute inset-0 bg-white/40" />
                </div></div>"#
                    .into(),
                [90, 90, 90, 255],
            ),
        ];
        let columns = cases.len();
        let width = 16 * columns;
        let cells: String = cases.iter().map(|(cell, _)| cell.as_str()).collect();
        let scene = scene(
            "blend-modes",
            &format!(
                r#"export const meta = {{ width: {width}, height: 16, fps: 30, duration: 1 }};
                export default function Video() {{
                  return <div class="size-full grid grid-cols-{columns}">{cells}</div>
                }}"#
            ),
        );

        // when a transparent frame is rendered,
        let frame = Renderer::new(scene.meta, &std::env::temp_dir(), true)
            .unwrap()
            .render_frame(scene.frame(0.).unwrap())
            .unwrap();

        // then each cell has the browser's color.
        for (i, (cell, expected)) in cases.into_iter().enumerate() {
            let pixel = &frame.as_bytes()[(8 * width + 16 * i + 8) * 4..][..4];
            assert_eq!(pixel, expected, "{cell}");
        }
    }

    #[test]
    fn should_fade_an_element_and_its_children_as_one() {
        // Given 16 px cells on white, each with a faded element whose opaque blue child covers
        // its black background and a red child, and the color at the cell's center, as BGR,
        let faded = |class: &str| {
            format!(
                r#"<div class="size-full relative bg-black {class}">
                  <div class="absolute inset-0 bg-[#ff0000]" />
                  <div class="absolute inset-0 bg-[#0000ff]" />
                </div>"#
            )
        };
        let (half, quarter, white) = ([255, 128, 128], [255, 191, 191], [255; 3]);
        let cases = [
            (faded("opacity-50"), half),
            (faded("opacity-50 rotate-45 shadow-xl"), half),
            // an element that is faded inside a faded one fades twice
            (format!(r#"<div class="size-full opacity-50">{}</div>"#, faded("opacity-50")), quarter),
            // children that reach out of the faded element are drawn there too
            (format!(r#"<div class="size-1 opacity-50"><div class="size-4">{}</div></div>"#, faded("")), half),
            // an ancestor's clip applies, with overlapping children and with a single one
            (format!(r#"<div class="size-1 overflow-hidden"><div class="size-4">{}</div></div>"#, faded("opacity-50")), white),
            (r#"<div class="size-1 overflow-hidden"><div class="size-4 bg-black opacity-50" /></div>"#.into(), white),
            // a blend mode inside stays inside: blue × white, not blue × the red behind
            (
                r#"<div class="size-full bg-[#ff0000]"><div class="size-full bg-white opacity-50">
                  <div class="size-full bg-[#0000ff] mix-blend-multiply" />
                </div></div>"#
                    .into(),
                [128, 0, 128],
            ),
        ];
        let columns = cases.len();
        let width = 16 * columns;
        let cells: String = (cases.iter())
            .map(|(cell, _)| format!(r#"<div class="size-4 overflow-hidden">{cell}</div>"#))
            .collect();
        let scene = scene(
            "group-opacity",
            &format!(
                r#"export const meta = {{ width: {width}, height: 16, fps: 30, duration: 1 }};
                export default function Video() {{
                  return <div class="size-full flex bg-white">{cells}</div>
                }}"#
            ),
        );

        // when the frame is rendered,
        let frame = renderer(&scene)
            .render_frame(scene.frame(0.).unwrap())
            .unwrap();

        // then each cell has the browser's color, within rounding.
        for (i, (cell, expected)) in cases.into_iter().enumerate() {
            let pixel = &frame.as_bytes()[(8 * width + 16 * i + 8) * 4..][..3];
            let close = pixel.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1);
            assert!(close, "{pixel:?}, not {expected:?}: {cell}");
        }
    }

    #[test]
    fn should_keep_the_corners_of_a_turning_clip_when_its_angle_is_zero() {
        // Given red boxes that fill rounded clips on white, which a turn to 0 degrees ends in,
        let red = r#"<div class="size-full bg-[#ff0000]" />"#;
        let clip = |style: &str| {
            format!(r#"<div class="size-4 rounded-full overflow-hidden" style={{{{ {style} }}}}>{red}</div>"#)
        };
        let (square, round) = ([0, 0, 255], [255; 3]);
        let cases = [
            (clip("rotate: 8 * (1 - t)"), square),
            (clip("rotateY: 90 * (1 - t)"), square),
            (format!("<div style={{{{ rotate: 8 * (1 - t) }}}}>{}</div>", clip("")), square),
            (clip("scale: t, x: 1 - t"), round),
        ];
        let width = 16 * cases.len();
        let cells: String = (cases.iter())
            .map(|(cell, _)| format!(r#"<div class="size-4">{cell}</div>"#))
            .collect();
        let scene = scene(
            "turning-clip",
            &format!(
                r#"export const meta = {{ width: {width}, height: 16, fps: 30, duration: 2 }};
                export default function Video({{ t }}) {{
                  return <div class="size-full flex bg-white">{cells}</div>
                }}"#
            ),
        );

        // when the frame at the end of the turn is rendered,
        let frame = renderer(&scene)
            .render_frame(scene.frame(1.).unwrap())
            .unwrap();

        // then a clip that turned is still a rectangle, and one that didn't is round.
        for (i, (cell, expected)) in cases.into_iter().enumerate() {
            let pixel = &frame.as_bytes()[16 * i * 4..][..3];
            assert_eq!(pixel, expected, "{cell}");
        }
    }

    #[test]
    fn should_recolor_filtered_elements_like_a_browser() {
        // Given 16 px boxes on black, each with color filters, which browsers clamp to 0..1
        // after every step,
        let cases = [
            // 0.2126 × 255
            (r#"<div class="bg-[#ff0000] grayscale" />"#, [54; 3]),
            // animated from t: 0.4 × 255 at t = 1
            (
                r#"<div class="bg-white" style={{ brightness: 0.4 * t }} />"#,
                [102; 3],
            ),
            // 0.25 × 255
            (r#"<div class="bg-black contrast-50" />"#, [64; 3]),
            // the straight color is clamped, so it stays 50% white
            (r#"<div class="bg-white/50 brightness-200" />"#, [128; 3]),
            // red is clamped to 1 before its luma is taken
            (
                r#"<div class="bg-[#ff0000] brightness-150 grayscale" />"#,
                [54; 3],
            ),
            // white is clamped to 1 before contrast: 0.75 × 255
            (
                r#"<div class="bg-white brightness-200 contrast-50" />"#,
                [191; 3],
            ),
            // (1, 0.75, 0) before saturate, then halfway to its luma, as BGR
            (
                r#"<div class="bg-[#ff8000] brightness-150 saturate-50" />"#,
                [96, 192, 223],
            ),
        ];
        let columns = cases.len();
        let width = 16 * columns;
        let boxes: String = cases.iter().map(|(div, _)| *div).collect();
        let scene = scene(
            "color-filters",
            &format!(
                r#"export const meta = {{ width: {width}, height: 16, fps: 30, duration: 2 }};
                export default function Video({{ t }}) {{
                  return <div class="size-full grid grid-cols-{columns} bg-black">{boxes}</div>
                }}"#
            ),
        );

        // when the frame at t = 1 is rendered,
        let frame = renderer(&scene)
            .render_frame(scene.frame(1.).unwrap())
            .unwrap();

        // then each box has the browser's color.
        for (i, (div, expected)) in cases.into_iter().enumerate() {
            let pixel = &frame.as_bytes()[(8 * width + 16 * i + 8) * 4..][..3];
            assert_eq!(pixel, expected, "{div}");
        }
    }

    #[test]
    fn should_smear_a_moving_box_over_half_a_frame_and_keep_static_pixels() {
        let scene = scene("smear", &format!("{META}{MOVING_BOX}"));
        let mut renderer = renderer(&scene);
        let blur = MotionBlur::default(); // 8 samples, 180°: the box moves 5 px while open
        let width = 640;

        let sharp = renderer.render_frame(scene.frame(1.).unwrap()).unwrap();
        let blurred = renderer
            .render_exposure(exposure(&scene, 1., Some(blur)).unwrap())
            .unwrap();

        // Green channel of row 150, which crosses the box (x 400..500 when the shutter opens).
        let row = |image: &BgraImage| -> Vec<u8> {
            image.as_bytes()[150 * width * 4..151 * width * 4]
                .chunks_exact(4)
                .map(|px| px[1])
                .collect()
        };
        let partial =
            |row: &[u8], xs: Range<usize>| row[xs].iter().filter(|&&v| v > 0 && v < 255).count();
        let (sharp_row, blurred_row) = (row(&sharp), row(&blurred));
        assert_eq!(
            partial(&sharp_row, 380..520),
            0,
            "the sharp box has hard edges"
        );
        let leading = partial(&blurred_row, 450..520);
        let trailing = partial(&blurred_row, 380..450);
        assert!(
            (4..=6).contains(&leading),
            "leading smear {leading} px: {:?}",
            &blurred_row[495..510]
        );
        assert!(
            (4..=6).contains(&trailing),
            "trailing smear {trailing} px: {:?}",
            &blurred_row[395..410]
        );

        // The static card (rows 240..340) is byte for byte the sharp frame's.
        let card = 240 * width * 4..340 * width * 4;
        assert!(sharp.as_bytes()[card.clone()] == blurred.as_bytes()[card]);
    }

    #[test]
    fn should_keep_cuts_and_the_last_frame_whole_with_motion_blur() {
        // Red for `red` seconds, then blue, at 24 fps: (red, duration, frame, expected RGB).
        for (red, duration, frame, rgb) in [
            (2.1, 3., 50, [255, 0, 0]), // a cut between frames 50 and 51 (2.083 s, 2.125 s)
            (2., 3., 47, [255, 0, 0]),  // a cut on the frame grid
            (2., 3., 48, [0, 0, 255]),
            (2., 4.1, 98, [0, 0, 255]), // the last frame (4.083 s) of 4.1 s
        ] {
            let scene = scene(
                "cut",
                &format!(
                    r#"import {{ Series }} from "gve"
                    export const meta = {{ width: 64, height: 36, fps: 24, duration: {duration} }}
                    export default () => <div class="size-full"><Series>
                      <Series.Sequence duration={{{red}}}><div class="size-full bg-[#ff0000]" /></Series.Sequence>
                      <Series.Sequence duration={{10}}><div class="size-full bg-[#0000ff]" /></Series.Sequence>
                    </Series></div>"#
                ),
            );
            let mut renderer = renderer(&scene);
            let t = f64::from(frame) / 24.;

            let sharp = renderer.render_frame(scene.frame(t).unwrap()).unwrap();
            let blurred = renderer
                .render_exposure(exposure(&scene, t, Some(MotionBlur::default())).unwrap())
                .unwrap();

            let center = &blurred.as_bytes()[(18 * 64 + 32) * 4..][..3];
            assert_eq!(
                [center[2], center[1], center[0]],
                rgb,
                "red {red}s, frame {frame}"
            );
            assert!(
                sharp.as_bytes() == blurred.as_bytes(),
                "red {red}s, frame {frame}"
            );
        }
    }

    #[test]
    fn should_average_subframes_in_linear_light() {
        let scene = scene("linear", &format!("{META}{MOVING_BOX}"));
        let mut renderer = renderer(&scene);
        // 5 samples over 180° put the box's subframes 1 px apart: right edges at 500..=504.
        let blur = MotionBlur {
            samples: 5,
            shutter: 180.,
        };

        let image = renderer
            .render_exposure(exposure(&scene, 1., Some(blur)).unwrap())
            .unwrap();

        // Pixel 500 + j is white in 4 - j of the 5 subframes: in linear light, (4 - j) / 5.
        let bytes = image.as_bytes();
        let actual: Vec<u8> = (500..505).map(|x| bytes[(150 * 640 + x) * 4 + 1]).collect();
        let expected: Vec<u8> = (0..5).map(|j| srgb(f64::from(4 - j) / 5.)).collect();
        assert_eq!(
            actual, expected,
            "not the sRGB-space mean [204, 153, 102, 51, 0]"
        );
    }

    #[test]
    fn should_stream_frames_in_order_with_the_pixels_of_single_frame_renders() {
        // The box moves for three frames, then stays put: with motion blur, frames switch
        // between several subframes (drawn serially) and one (submitted ahead).
        let scene = scene(
            "stream",
            &format!(
                r#"{META}
                export default function Video({{ t }}) {{
                  return <div class="size-full bg-black">
                    <div class="absolute bg-white" style={{{{ left: 100 + 300 * Math.min(t, 0.1), top: 100, width: 100, height: 100 }}}} />
                  </div>
                }}"#
            ),
        );
        let path = std::env::temp_dir().join(format!("gve-render-stream-{}", std::process::id()));
        let frames = 0..6;
        for flags in [
            None,
            Some(BlurFlags {
                samples: Some(4),
                shutter: None,
            }),
        ] {
            let out = path.join("out.bgra");
            let config = RenderConfig {
                quality: Quality::Standard,
                preset: None,
                encoder: None,
                format: OutputFormat::Raw,
                blur: flags,
            };
            render_video(
                path.join("scene.tsx").to_str().unwrap(),
                Some((frames.start, frames.end)),
                out.to_str().unwrap(),
                config,
            )
            .unwrap();
            let streamed = fs::read(&out).unwrap();

            let blur = MotionBlur::choose(None, flags).unwrap();
            let mut renderer = renderer(&scene);
            let frame_len = frame_byte_len(scene.meta, PixelPipe::Bgra);
            let singles: Vec<Vec<u8>> = frames
                .clone()
                .map(|i| {
                    let exposure = exposure(&scene, f64::from(i) / scene.meta.fps, blur).unwrap();
                    renderer.render_exposure(exposure).unwrap().into_bytes()
                })
                .collect();

            assert_eq!(streamed.len(), singles.len() * frame_len, "blur {flags:?}");
            let first_mismatch = streamed
                .chunks_exact(frame_len)
                .zip(&singles)
                .position(|(a, b)| a != b.as_slice());
            assert_eq!(first_mismatch, None, "blur {flags:?}");
        }
    }

    #[test]
    fn should_give_back_pixels_that_stay_put_exactly() {
        // Every byte value, opaque; and premultiplied pixels with partial alpha.
        let opaque: Vec<u8> = (0..=255).flat_map(|c| [c, 255 - c, c / 2, 255]).collect();
        let translucent = [
            [0, 0, 0, 0],
            [10, 20, 30, 40],
            [100, 0, 128, 128],
            [1, 2, 3, 254],
        ];
        for (pixels, premultiplied) in [(opaque, false), (translucent.concat(), true)] {
            // One subframe moves the first pixel of every block, so every block gets summed.
            let mut moved = pixels.clone();
            for px in moved.chunks_mut(BLOCK * 4) {
                px[..4].copy_from_slice(&[9, 9, 9, 255]);
            }
            let width = pixels.len() as u32 / 4;
            let mut sums = Accumulator::default();
            for (frame, weight) in [(&pixels, 3), (&moved, 1), (&pixels, 4)] {
                sums.add(frame, (width, 1, width * 4), false, premultiplied, weight);
            }
            let mean = sums.finish().to_vec();

            let mut expected = pixels.clone();
            if premultiplied {
                unpremultiply(&mut expected);
            }
            let kept = |bytes: &[u8]| -> Vec<u8> {
                bytes
                    .chunks(4)
                    .enumerate()
                    .filter(|(i, _)| i % BLOCK != 0)
                    .flat_map(|(_, px)| px.to_vec())
                    .collect()
            };
            assert_eq!(
                kept(&mean),
                kept(&expected),
                "premultiplied: {premultiplied}"
            );
            assert_ne!(mean[..4], expected[..4], "the moved pixel is blended");
        }
    }

    #[test]
    fn should_compare_pictures_without_audio() {
        let tree = |left: u32, audio_time: f64| -> Node {
            let mut div = Element::new(
                Kind::Div {},
                "",
                vec![
                    Node::Element(Element::new(
                        Kind::Audio {
                            src: "a.mp3".into(),
                            time: audio_time,
                            rate: 1.0,
                            volume: 1.0,
                            key: "a".into(),
                        },
                        "",
                        Vec::new(),
                    )),
                    Node::Text("text".into()),
                ],
            );
            div.style.insert("left".into(), serde_json::json!(left));
            Node::Element(div)
        };
        assert!(same_picture(&tree(0, 1.), &tree(0, 1.1)));
        assert!(!same_picture(&tree(0, 1.), &tree(1, 1.)));
    }

    #[test]
    fn validate_range_rejects_invalid_bounds() {
        assert_eq!(validate_range(None, 300).unwrap(), 0..300);
        assert_eq!(validate_range(Some((10, 20)), 300).unwrap(), 10..20);
        assert!(validate_range(Some((20, 20)), 300).is_err());
        assert!(validate_range(Some((25, 10)), 300).is_err());
        assert!(validate_range(Some((0, 301)), 300).is_err());
        assert!(validate_range(None, 0).is_err());
    }

    #[test]
    fn png_seq_path_fills_exactly_one_frame_number() {
        for (pattern, expected) in [
            ("f-%05d.png", Some("f-00042.png")),
            ("dir/%d.png", Some("dir/42.png")),
            ("%3d.png", None),
            ("single.png", None),
            ("%d-%d.png", None),
        ] {
            assert_eq!(png_seq_path(pattern, 42).as_deref(), expected, "{pattern}");
        }
    }

    #[test]
    fn temp_output_path_preserves_extension_and_skips_special_paths() {
        assert_eq!(temp_output_path(Path::new("-")), None);
        assert_eq!(temp_output_path(Path::new("/dev/null")), None);
        let tmp = temp_output_path(Path::new("out/video.mp4")).unwrap();
        assert_eq!(tmp.parent(), Some(Path::new("out")));
        assert_eq!(tmp.extension().and_then(|e| e.to_str()), Some("mp4"));
        assert!(tmp.file_name().unwrap().to_string_lossy().starts_with(".video."));
    }
}
