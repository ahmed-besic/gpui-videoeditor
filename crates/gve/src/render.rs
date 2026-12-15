//! Headless GPUI rendering: single-worker loop with reusable GPU readback buffer,
//! zero-copy AVX2 BGRA->YUV420p conversion, async writer thread, and atomic temp outputs.

use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    ops::Range,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow, bail};
use gpui::{
    AnyWindowHandle, AppContext as _, BgraImage, Context, Entity, HeadlessAppContext, IntoElement,
    ParentElement as _, Render, Styled as _, Window, black, div, px, relative, size,
};
use gpui_renderer_wgpu::{CosmicTextSystem, WgpuHeadlessRenderer};

use crate::{
    assets::{self, Assets},
    bridge::Bridge,
    js::{Meta, Scene},
    tree::Node,
};

/// Recycled frame buffers shared between the render thread and async writer thread.
const WRITE_QUEUE_BUFFERS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// Fast preview encoding (`ultrafast`, CRF 23).
    Draft,
    /// Default balanced encoding (`superfast`, CRF 21): higher PSNR/SSIM than x264
    /// `medium` CRF 23 at ~3.6x less encode CPU and ~380 MB less ffmpeg RAM.
    Standard,
    /// High archival quality (`fast`, CRF 18).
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Mp4,
    Raw,
}

impl OutputFormat {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "mp4" => Ok(Self::Mp4),
            "raw" => Ok(Self::Raw),
            _ => bail!("invalid format '{s}': expected mp4 or raw"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PixelPipe {
    Yuv420p,
    Bgra,
}

#[derive(Clone, Copy, Debug)]
pub struct RenderConfig {
    pub quality: Quality,
    pub format: OutputFormat,
}

impl RenderConfig {
    fn pixel_pipe(self) -> PixelPipe {
        match (self.format, self.quality) {
            (OutputFormat::Raw, _) | (_, Quality::Lossless) => PixelPipe::Bgra,
            (OutputFormat::Mp4, _) => PixelPipe::Yuv420p,
        }
    }
}

fn x264_threads() -> u32 {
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
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let children = match &self.tree {
            Some(tree) => Bridge::new(cx).root(tree),
            None => Vec::new(),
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
    pub timings: Timings,
}

#[derive(Default, Clone, Copy)]
pub struct Timings {
    pub frames: u32,
    pub js: Duration,
    pub layout_paint: Duration,
    pub gpu_readback: Duration,
    pub color_convert: Duration,
    pub pipe_write: Duration,
}

impl Timings {
    pub fn report(&self, total: Duration) {
        let n = self.frames.max(1);
        let per = |d: Duration| d.as_secs_f64() * 1000. / f64::from(n);
        eprintln!(
            "frames={} total={:.2}s ({:.1} fps) | per frame ms: js={:.2} layout+paint={:.2} gpu+readback={:.2} convert={:.2} pipe_write={:.2}",
            self.frames,
            total.as_secs_f64(),
            f64::from(self.frames) / total.as_secs_f64(),
            per(self.js),
            per(self.layout_paint),
            per(self.gpu_readback),
            per(self.color_convert),
            per(self.pipe_write),
        );
    }
}

impl Renderer {
    /// A renderer for `meta`-sized frames of the scene in the `project` folder.
    pub fn new(meta: Meta, project: &Path) -> Result<Self> {
        // Bundled and project fonts only, so output doesn't depend on the machine's fonts.
        let text_system = Arc::new(CosmicTextSystem::new_without_system_fonts(assets::SANS));
        let mut cx = HeadlessAppContext::with_platform(text_system, Arc::new(()), || {
            Ok(Some(Box::new(WgpuHeadlessRenderer::new()?)))
        });
        let fonts = assets::fonts(project)?;
        // The app's text system is the one windows use; register before the first draw.
        let families = cx.update(|cx| -> Result<_> {
            cx.text_system().add_fonts(fonts)?;
            Ok(cx.text_system().all_font_names())
        })?;
        cx.update(|cx| cx.set_global(Assets::new(project.to_path_buf(), families)));
        let window_size = size(px(meta.width as f32), px(meta.height as f32));
        let window = cx.open_window(window_size, |_, cx| cx.new(|_| Root { tree: None }))?;
        let root = window.entity(&cx).context("window has no root view")?;
        let window = window.into();
        // The test window defaults to a 2x display; one logical pixel must be one video pixel.
        cx.simulate_window_scale_factor_change(window, 1.0);
        Ok(Self {
            cx,
            window,
            root,
            timings: Timings::default(),
        })
    }

    /// Draws `tree` and reads the frame back. Images and SVGs load synchronously while
    /// drawing, so the first draw is complete: there's no pending work to settle.
    pub fn render_frame(&mut self, tree: Node) -> Result<BgraImage> {
        let start = Instant::now();
        self.draw_tree(tree)?;
        let after_draw = Instant::now();

        let image = self.cx.capture_screenshot(self.window)?;
        let done = Instant::now();

        let timings = &mut self.timings;
        timings.frames += 1;
        timings.layout_paint += after_draw - start;
        timings.gpu_readback += done - after_draw;
        Ok(image)
    }

    fn draw_tree(&mut self, tree: Node) -> Result<()> {
        let root = self.root.clone();
        self.cx.update_window(self.window, |_, window, cx| {
            root.update(cx, |root, _| root.tree = Some(tree));
            window.refresh();
            window.draw(cx).clear(cx);
        })?;
        Ok(())
    }

    fn render_frame_into(&mut self, tree: Node, pipe: PixelPipe, dst: &mut Vec<u8>) -> Result<()> {
        let start = Instant::now();
        self.draw_tree(tree)?;
        let after_draw = Instant::now();

        let mut convert_dur = Duration::ZERO;
        self.cx
            .capture_screenshot_with(self.window, |mapped, width, height, stride, is_rgba| {
                let c_start = Instant::now();
                match pipe {
                    PixelPipe::Yuv420p => {
                        bgra_to_yuv420p(mapped, width, height, stride, is_rgba, dst);
                    }
                    PixelPipe::Bgra => {
                        copy_bgra_unpadded(mapped, width, height, stride, is_rgba, dst);
                    }
                }
                convert_dur = c_start.elapsed();
                Ok(())
            })?;
        let after_readback = Instant::now();

        let timings = &mut self.timings;
        timings.frames += 1;
        timings.layout_paint += after_draw - start;
        timings.color_convert += convert_dur;
        timings.gpu_readback += (after_readback - after_draw).saturating_sub(convert_dur);
        Ok(())
    }
}

enum WriterMsg {
    Frame(Vec<u8>),
    Finish,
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
    fn open(meta: Meta, config: RenderConfig, out: &str) -> Result<Self> {
        let final_path = PathBuf::from(out);
        let temp_path = temp_output_path(&final_path);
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
            OutputFormat::Mp4 => {
                let in_pix_fmt = match pipe {
                    PixelPipe::Yuv420p => "yuv420p",
                    PixelPipe::Bgra => "bgra",
                };
                let is_yuv = !matches!(config.quality, Quality::Lossless);
                let bt709_tags = [
                    "-colorspace",
                    "bt709",
                    "-color_primaries",
                    "bt709",
                    "-color_trc",
                    "bt709",
                    "-color_range",
                    "tv",
                ];
                let mut cmd = Command::new("ffmpeg");
                cmd.args([
                    "-y",
                    "-loglevel",
                    "error",
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    in_pix_fmt,
                ])
                .args(["-s", &format!("{}x{}", meta.width, meta.height)])
                .args(["-r", &meta.fps.to_string()]);
                if is_yuv {
                    // Tag raw YUV input as BT.709 tv-range so ffmpeg does not insert a
                    // BT.601->BT.709 swscale conversion and propagates all VUI/colr tags.
                    cmd.args(bt709_tags);
                }
                cmd.args(["-i", "-"]);

                match config.quality {
                    Quality::Draft => {
                        cmd.args(["-c:v", "libx264", "-preset", "ultrafast", "-crf", "23"]);
                        cmd.args(["-pix_fmt", "yuv420p"]);
                    }
                    Quality::Standard => {
                        cmd.args(["-c:v", "libx264", "-preset", "superfast", "-crf", "21"]);
                        cmd.args(["-pix_fmt", "yuv420p"]);
                    }
                    Quality::High => {
                        cmd.args(["-c:v", "libx264", "-preset", "fast", "-crf", "18"]);
                        cmd.args(["-pix_fmt", "yuv420p"]);
                    }
                    Quality::Lossless => {
                        cmd.args(["-c:v", "libx264rgb", "-preset", "ultrafast", "-crf", "0"]);
                        cmd.args(["-pix_fmt", "bgr24"]);
                    }
                }
                if is_yuv {
                    cmd.args(bt709_tags);
                }
                cmd.args(["-threads", &x264_threads().to_string()]);
                cmd.arg(target_path).stdin(Stdio::piped());

                let mut child = cmd.spawn().context("spawning ffmpeg")?;
                let stdin = child.stdin.take().context("ffmpeg stdin")?;
                SinkOutput::Ffmpeg {
                    child,
                    stdin: Some(stdin),
                }
            }
        };

        Ok(Self {
            output,
            temp_path,
            final_path,
        })
    }

    fn write_frame(&mut self, bytes: &[u8]) -> Result<()> {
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

    fn finish(mut self) -> Result<()> {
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
            self.remove_temp();
            return Err(err);
        }

        if let Some(temp) = self.temp_path.take() {
            if let Err(err) = fs::rename(&temp, &self.final_path).with_context(|| {
                format!(
                    "renaming {} to {}",
                    temp.display(),
                    self.final_path.display()
                )
            }) {
                let _ = fs::remove_file(&temp);
                return Err(err);
            }
        }
        Ok(())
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
        self.remove_temp();
    }

    fn remove_temp(&mut self) {
        if let Some(temp) = self.temp_path.take() {
            let _ = fs::remove_file(&temp);
        }
    }
}

impl Drop for FrameSink {
    fn drop(&mut self) {
        if !matches!(self.output, SinkOutput::Closed) || self.temp_path.is_some() {
            self.abort();
        }
    }
}

fn frame_byte_len(meta: Meta, pipe: PixelPipe) -> usize {
    let w = meta.width as usize;
    let h = meta.height as usize;
    match pipe {
        PixelPipe::Bgra => w * h * 4,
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

/// The project folder: the scene file's folder. Asset paths and `fonts/` are relative to it.
pub fn project_dir(scene_path: &str) -> &Path {
    match Path::new(scene_path).parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    }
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
    let frames = validate_range(range, meta.total_frames())?;
    let pipe = config.pixel_pipe();
    let buf_len = frame_byte_len(meta, pipe);

    let (free_tx, free_rx) = mpsc::channel::<Vec<u8>>();
    for _ in 0..WRITE_QUEUE_BUFFERS {
        let _ = free_tx.send(vec![0u8; buf_len]);
    }
    let (done_tx, done_rx) = mpsc::channel::<WriterMsg>();

    let mut sink = FrameSink::open(meta, config, out)?;
    let writer_handle = thread::Builder::new()
        .name("gve-writer".into())
        .spawn(move || -> Result<Duration> {
            let mut pipe_write = Duration::ZERO;
            let mut finished_cleanly = false;
            while let Ok(msg) = done_rx.recv() {
                match msg {
                    WriterMsg::Frame(buf) => {
                        let t0 = Instant::now();
                        if let Err(err) = sink.write_frame(&buf) {
                            sink.abort();
                            return Err(err);
                        }
                        pipe_write += t0.elapsed();
                        let _ = free_tx.send(buf);
                    }
                    WriterMsg::Finish => {
                        finished_cleanly = true;
                        break;
                    }
                }
            }
            if !finished_cleanly {
                sink.abort();
                return Ok(pipe_write);
            }
            sink.finish()?;
            Ok(pipe_write)
        })
        .context("spawning writer thread")?;

    let mut renderer = Renderer::new(meta, project_dir(scene_path))?;
    let render_result: Result<()> = (|| {
        for index in frames {
            let Ok(mut buf) = free_rx.recv() else {
                // Writer exited early (likely a pipe error); break so we surface its error.
                break;
            };
            let start = Instant::now();
            let tree = scene.frame(f64::from(index) / meta.fps)?;
            renderer.timings.js += start.elapsed();
            renderer.render_frame_into(tree, pipe, &mut buf)?;
            if done_tx.send(WriterMsg::Frame(buf)).is_err() {
                break;
            }
        }
        let _ = done_tx.send(WriterMsg::Finish);
        Ok(())
    })();

    drop(done_tx);
    let writer_res = writer_handle
        .join()
        .map_err(|_| anyhow!("writer thread panicked"))?;

    render_result?;
    renderer.timings.pipe_write = writer_res?;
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

    bgra_to_yuv420p_scalar(src, w, h, stride, is_rgba, y_plane, u_plane, v_plane);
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
    fn temp_output_path_preserves_extension_and_skips_special_paths() {
        assert_eq!(temp_output_path(Path::new("-")), None);
        assert_eq!(temp_output_path(Path::new("/dev/null")), None);
        let tmp = temp_output_path(Path::new("out/video.mp4")).unwrap();
        assert_eq!(tmp.parent(), Some(Path::new("out")));
        assert_eq!(tmp.extension().and_then(|e| e.to_str()), Some("mp4"));
        assert!(tmp.file_name().unwrap().to_string_lossy().starts_with(".video."));
    }
}
