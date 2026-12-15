//! Headless GPUI rendering: reusable readback ring, SIMD BGRA->YUV420p conversion,
//! zero-copy duplicate-frame skipping, and in-process multi-worker rendering into one ordered stream.

use std::{
    borrow::Cow,
    collections::BTreeMap,
    fmt::Write as _,
    fs::File,
    io::{self, BufWriter, Write},
    ops::Range,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow, bail};
use gpui::{
    AnyWindowHandle, AppContext as _, BgraImage, Context, Entity, HeadlessAppContext, IntoElement,
    ParentElement as _, Render, Styled as _, Window, div, px, size,
};
use gpui_renderer_wgpu::{CosmicTextSystem, WgpuHeadlessRenderer};

use crate::{
    bridge::{self, Node},
    js::{Meta, Scene},
};

const FONT: &str = "IBM Plex Sans";
const FONTS: &[&[u8]] = &[
    include_bytes!("../../../vendor/gpui/assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf"),
    include_bytes!("../../../vendor/gpui/assets/fonts/ibm-plex-sans/IBMPlexSans-SemiBold.ttf"),
];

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
pub enum PixelPipe {
    Yuv420p,
    Bgra,
}

#[derive(Clone, Copy, Debug)]
pub struct RenderConfig {
    pub quality: Quality,
    pub format: OutputFormat,
    pub workers: u32,
    pub pixel_pipe: PixelPipe,
    pub pipelined_readback: bool,
    pub x264_threads: Option<u32>,
}

impl RenderConfig {
    pub fn effective_pipe(&self) -> PixelPipe {
        match (self.format, self.quality) {
            (OutputFormat::Raw, _) | (_, Quality::Lossless) => PixelPipe::Bgra,
            (OutputFormat::Mp4, _) => self.pixel_pipe,
        }
    }

    pub fn effective_x264_threads(&self) -> u32 {
        if let Some(t) = self.x264_threads {
            return t;
        }
        // x264 defaults to 1.5x logical cores, allocating extra lookahead frame buffers
        // (~70-80 MB) and contending with llvmpipe. Cap at 4 (or cores-1 on larger hosts).
        let cores = thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(4);
        cores.saturating_sub(1).clamp(2, 6)
    }
}

/// The root view: whatever tree the current frame produced.
struct Root {
    tree: Option<Node>,
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .relative()
            .font_family(FONT)
            .children(self.tree.take().map(bridge::element))
    }
}

pub struct Renderer {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    root: Entity<Root>,
    scene: Scene,
    pub timings: Timings,
}

#[derive(Default, Clone, Copy)]
pub struct Timings {
    pub frames: u32,
    pub reused_frames: u32,
    pub js: Duration,
    pub layout_paint: Duration,
    pub gpu_submit: Duration,
    pub gpu_readback: Duration,
    pub color_convert: Duration,
    pub pipe_write: Duration,
}

impl Timings {
    fn accumulate(&mut self, other: &Timings) {
        self.frames += other.frames;
        self.reused_frames += other.reused_frames;
        self.js += other.js;
        self.layout_paint += other.layout_paint;
        self.gpu_submit += other.gpu_submit;
        self.gpu_readback += other.gpu_readback;
        self.color_convert += other.color_convert;
        self.pipe_write += other.pipe_write;
    }

    pub fn report(&self, total: Duration) {
        let n = self.frames.max(1);
        let per = |d: Duration| d.as_secs_f64() * 1000. / f64::from(n);
        if self.reused_frames > 0 {
            eprintln!(
                "frames={} (reused={}) total={:.2}s ({:.1} fps) | per frame ms: js={:.2} layout+paint={:.2} gpu_submit={:.2} readback={:.2} convert={:.2} pipe_write={:.2}",
                self.frames,
                self.reused_frames,
                total.as_secs_f64(),
                f64::from(self.frames) / total.as_secs_f64(),
                per(self.js),
                per(self.layout_paint),
                per(self.gpu_submit),
                per(self.gpu_readback),
                per(self.color_convert),
                per(self.pipe_write),
            );
        } else {
            eprintln!(
                "frames={} total={:.2}s ({:.1} fps) | per frame ms: js={:.2} layout+paint={:.2} gpu_submit={:.2} readback={:.2} convert={:.2} pipe_write={:.2}",
                self.frames,
                total.as_secs_f64(),
                f64::from(self.frames) / total.as_secs_f64(),
                per(self.js),
                per(self.layout_paint),
                per(self.gpu_submit),
                per(self.gpu_readback),
                per(self.color_convert),
                per(self.pipe_write),
            );
        }
    }
}

/// Exact structural key for a `Node` tree, formatted into a reused `String` with zero allocations
/// after warmup. Used to detect identical consecutive frames deterministically.
fn write_tree_key(tree: &Node, key: &mut String) {
    key.clear();
    let _ = write!(key, "{tree:?}");
}

struct InflightFrame {
    index: u32,
    buf: PooledFrame,
    key: String,
}

impl Renderer {
    pub fn new(scene: Scene) -> Result<Self> {
        Self::new_with_isolation(scene, false)
    }

    pub fn new_isolated(scene: Scene) -> Result<Self> {
        Self::new_with_isolation(scene, true)
    }

    fn new_with_isolation(scene: Scene, isolated: bool) -> Result<Self> {
        // Bundled fonts only, so output doesn't depend on the machine's fonts.
        let text_system = Arc::new(CosmicTextSystem::new_without_system_fonts(FONT));
        let mut cx = HeadlessAppContext::with_platform(text_system, Arc::new(()), move || {
            let renderer = if isolated {
                WgpuHeadlessRenderer::new_isolated()?
            } else {
                WgpuHeadlessRenderer::new()?
            };
            Ok(Some(Box::new(renderer)))
        });
        cx.text_system()
            .add_fonts(FONTS.iter().map(|f| Cow::Borrowed(*f)).collect())?;
        let window_size = size(px(scene.meta.width as f32), px(scene.meta.height as f32));
        let window = cx.open_window(window_size, |_, cx| cx.new(|_| Root { tree: None }))?;
        let root = window.entity(&cx).context("window has no root view")?;
        let window = window.into();
        // The test window defaults to a 2x display; one logical pixel must be one video pixel.
        cx.simulate_window_scale_factor_change(window, 1.0);
        Ok(Self {
            cx,
            window,
            root,
            scene,
            timings: Timings::default(),
        })
    }

    pub fn render_frame(&mut self, t: f64) -> Result<BgraImage> {
        let start = Instant::now();
        let tree = self.scene.frame(t)?;
        let after_js = Instant::now();

        self.draw_tree(tree)?;
        let after_draw = Instant::now();

        let image = self.cx.capture_screenshot(self.window)?;
        let done = Instant::now();

        let timings = &mut self.timings;
        timings.frames += 1;
        timings.js += after_js - start;
        timings.layout_paint += after_draw - after_js;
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

    fn eval_js(&mut self, index: u32) -> Result<Node> {
        let t = f64::from(index) / f64::from(self.scene.meta.fps);
        let start = Instant::now();
        let tree = self.scene.frame(t)?;
        self.timings.js += start.elapsed();
        Ok(tree)
    }

    fn draw_and_submit(&mut self, tree: Node) -> Result<()> {
        let start = Instant::now();
        self.draw_tree(tree)?;
        let after_draw = Instant::now();

        self.cx.submit_screenshot(self.window)?;
        let after_submit = Instant::now();

        self.timings.layout_paint += after_draw - start;
        self.timings.gpu_submit += after_submit - after_draw;
        Ok(())
    }

    fn finish_frame_into(&mut self, pipe: PixelPipe, dst: &mut Vec<u8>) -> Result<()> {
        let start = Instant::now();
        let mut convert_dur = Duration::ZERO;
        self.cx
            .finish_screenshot_with(self.window, |mapped, width, height, stride, is_rgba| {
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
        let total = start.elapsed();
        self.timings.frames += 1;
        self.timings.color_convert += convert_dur;
        self.timings.gpu_readback += total.saturating_sub(convert_dur);
        Ok(())
    }

    /// Runs this renderer's worker loop, pulling frames from `next_frame` up to `end`,
    /// reusing identical consecutive frames with zero copies, and optionally pipelining GPU
    /// submission with readback.
    #[allow(clippy::too_many_arguments)]
    fn run_worker_loop(
        &mut self,
        next_frame: &AtomicU32,
        end: u32,
        cancel: &AtomicBool,
        pipe: PixelPipe,
        pipelined: bool,
        pool: &Arc<BufferPool>,
        done_tx: &mpsc::Sender<(u32, Arc<PooledFrame>)>,
    ) -> Result<()> {
        let claim_frame = || -> Option<u32> {
            let idx = next_frame.fetch_add(1, Ordering::Relaxed);
            (idx < end).then_some(idx)
        };

        // Cache of the most recently completed frame on this worker for zero-copy static holds.
        let mut last_frame: Option<(String, Arc<PooledFrame>)> = None;
        let mut key_scratch = String::with_capacity(4096);

        if !pipelined {
            while !cancel.load(Ordering::Relaxed) {
                let Some(idx) = claim_frame() else {
                    break;
                };
                let tree = self.eval_js(idx)?;
                write_tree_key(&tree, &mut key_scratch);
                if let Some((prev_key, prev_frame)) = &last_frame
                    && *prev_key == key_scratch
                {
                    self.timings.frames += 1;
                    self.timings.reused_frames += 1;
                    if done_tx.send((idx, Arc::clone(prev_frame))).is_err() {
                        break;
                    }
                    continue;
                }
                // Release our reference to the previous frame BEFORE blocking on pool.take()
                // so a worker never holds a buffer while waiting for another.
                drop(last_frame.take());
                let Some(mut buf) = BufferPool::take(pool) else {
                    break;
                };
                self.draw_and_submit(tree)?;
                self.finish_frame_into(pipe, &mut buf.data)?;
                let shared = Arc::new(buf);
                if done_tx.send((idx, Arc::clone(&shared))).is_err() {
                    break;
                }
                let mut saved_key = String::new();
                std::mem::swap(&mut saved_key, &mut key_scratch);
                last_frame = Some((saved_key, shared));
            }
            return Ok(());
        }

        // Deadlock-free double-buffered readback:
        // Only speculate on frame N+1 with non-blocking try_take() so the worker
        // holding the oldest frame can never block waiting for a second buffer.
        let mut inflight: Option<InflightFrame> = None;
        let mut next_key_scratch = String::with_capacity(4096);
        loop {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            if inflight.is_none() {
                let Some(idx) = claim_frame() else {
                    break;
                };
                let tree = self.eval_js(idx)?;
                write_tree_key(&tree, &mut key_scratch);
                if let Some((prev_key, prev_frame)) = &last_frame
                    && *prev_key == key_scratch
                {
                    self.timings.frames += 1;
                    self.timings.reused_frames += 1;
                    if done_tx.send((idx, Arc::clone(prev_frame))).is_err() {
                        break;
                    }
                    continue;
                }
                drop(last_frame.take());
                let Some(buf) = BufferPool::take(pool) else {
                    break;
                };
                self.draw_and_submit(tree)?;
                let mut frame_key = String::new();
                std::mem::swap(&mut frame_key, &mut key_scratch);
                inflight = Some(InflightFrame {
                    index: idx,
                    buf,
                    key: frame_key,
                });
            }

            // Try to overlap JS+layout+GPU submit for the next frame while the
            // current frame finishes rasterizing on the GPU.
            let mut next_inflight: Option<InflightFrame> = None;
            let mut deferred_reuse: Option<u32> = None;
            if let Some(next_buf) = BufferPool::try_take(pool) {
                if let Some(next_idx) = claim_frame() {
                    let next_tree = self.eval_js(next_idx)?;
                    write_tree_key(&next_tree, &mut next_key_scratch);
                    if inflight
                        .as_ref()
                        .is_some_and(|curr| curr.key == next_key_scratch)
                    {
                        // Frame N+1 is identical to frame N currently on the GPU:
                        // return the unused buffer and reuse frame N's output once ready.
                        drop(next_buf);
                        deferred_reuse = Some(next_idx);
                    } else {
                        self.draw_and_submit(next_tree)?;
                        let mut frame_key = String::new();
                        std::mem::swap(&mut frame_key, &mut next_key_scratch);
                        next_inflight = Some(InflightFrame {
                            index: next_idx,
                            buf: next_buf,
                            key: frame_key,
                        });
                    }
                }
            }

            let mut curr = inflight.take().unwrap();
            self.finish_frame_into(pipe, &mut curr.buf.data)?;
            let shared = Arc::new(curr.buf);
            if done_tx.send((curr.index, Arc::clone(&shared))).is_err() {
                if next_inflight.is_some() {
                    let _ = self
                        .cx
                        .finish_screenshot_with(self.window, |_, _, _, _, _| Ok(()));
                }
                break;
            }
            if let Some(reuse_idx) = deferred_reuse {
                self.timings.frames += 1;
                self.timings.reused_frames += 1;
                if done_tx.send((reuse_idx, Arc::clone(&shared))).is_err() {
                    break;
                }
            }
            last_frame = Some((curr.key, shared));
            inflight = next_inflight;
        }

        if let Some(mut curr) = inflight {
            self.finish_frame_into(pipe, &mut curr.buf.data)?;
            let _ = done_tx.send((curr.index, Arc::new(curr.buf)));
        }
        Ok(())
    }
}

struct PoolState {
    buffers: Vec<Vec<u8>>,
    closed: bool,
}

/// Bounded, non-blocking-capable pool of recycled frame buffers.
struct BufferPool {
    state: Mutex<PoolState>,
    ready: Condvar,
}

struct PooledFrame {
    data: Vec<u8>,
    pool: Arc<BufferPool>,
}

impl Drop for PooledFrame {
    fn drop(&mut self) {
        let data = std::mem::take(&mut self.data);
        if !data.is_empty() {
            self.pool.put(data);
        }
    }
}

impl BufferPool {
    fn new(count: usize, buf_len: usize) -> Arc<Self> {
        let buffers = (0..count).map(|_| vec![0u8; buf_len]).collect();
        Arc::new(Self {
            state: Mutex::new(PoolState {
                buffers,
                closed: false,
            }),
            ready: Condvar::new(),
        })
    }

    fn take(pool: &Arc<Self>) -> Option<PooledFrame> {
        let mut guard = pool.state.lock().ok()?;
        loop {
            if let Some(data) = guard.buffers.pop() {
                return Some(PooledFrame {
                    data,
                    pool: Arc::clone(pool),
                });
            }
            if guard.closed {
                return None;
            }
            guard = pool.ready.wait(guard).ok()?;
        }
    }

    fn try_take(pool: &Arc<Self>) -> Option<PooledFrame> {
        let data = pool.state.lock().ok()?.buffers.pop()?;
        Some(PooledFrame {
            data,
            pool: Arc::clone(pool),
        })
    }

    fn put(&self, buf: Vec<u8>) {
        if let Ok(mut guard) = self.state.lock() {
            guard.buffers.push(buf);
            self.ready.notify_one();
        }
    }

    fn close(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.closed = true;
            self.ready.notify_all();
        }
    }
}

enum FrameSink {
    Ffmpeg {
        child: Child,
        stdin: Option<ChildStdin>,
    },
    RawFile(BufWriter<File>),
    RawStdout(BufWriter<io::Stdout>),
}

impl FrameSink {
    fn open(meta: Meta, config: RenderConfig, out: &str) -> Result<Self> {
        let pipe = config.effective_pipe();
        match config.format {
            OutputFormat::Raw => {
                if out == "-" {
                    Ok(Self::RawStdout(BufWriter::with_capacity(
                        1024 * 1024,
                        io::stdout(),
                    )))
                } else {
                    let file = File::create(out).with_context(|| format!("creating {out}"))?;
                    Ok(Self::RawFile(BufWriter::with_capacity(1024 * 1024, file)))
                }
            }
            OutputFormat::Mp4 => {
                let in_pix_fmt = match pipe {
                    PixelPipe::Yuv420p => "yuv420p",
                    PixelPipe::Bgra => "bgra",
                };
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
                .args(["-r", &meta.fps.to_string(), "-i", "-"]);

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
                cmd.args(["-threads", &config.effective_x264_threads().to_string()]);
                cmd.arg(out).stdin(Stdio::piped());

                let mut child = cmd.spawn().context("spawning ffmpeg")?;
                let stdin = child.stdin.take().context("ffmpeg stdin")?;
                Ok(Self::Ffmpeg {
                    child,
                    stdin: Some(stdin),
                })
            }
        }
    }

    fn write_frame(&mut self, bytes: &[u8]) -> Result<()> {
        match self {
            Self::Ffmpeg { stdin, .. } => stdin
                .as_mut()
                .context("ffmpeg stdin closed")?
                .write_all(bytes)
                .context("writing to ffmpeg"),
            Self::RawFile(w) => w.write_all(bytes).context("writing raw frame"),
            Self::RawStdout(w) => w.write_all(bytes).context("writing raw frame to stdout"),
        }
    }

    fn finish(mut self) -> Result<()> {
        match &mut self {
            Self::Ffmpeg { child, stdin } => {
                drop(stdin.take());
                let status = child.wait().context("waiting for ffmpeg")?;
                if !status.success() {
                    bail!("ffmpeg failed: {status}");
                }
                Ok(())
            }
            Self::RawFile(w) => w.flush().context("flushing raw output"),
            Self::RawStdout(w) => w.flush().context("flushing raw stdout"),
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

/// Renders `range` (or all frames if `None`) using `config.workers` in-process renderers
/// into a single ordered output stream.
pub fn render_video(
    scene_path: &str,
    range: Option<Range<u32>>,
    out: &str,
    config: RenderConfig,
) -> Result<Timings> {
    let initial_scene = Scene::load(scene_path)?;
    let meta = initial_scene.meta;
    let frames = range.unwrap_or(0..meta.total_frames());
    let pipe = config.effective_pipe();
    let workers = config.workers.max(1).min((frames.end - frames.start).max(1));
    let buf_len = frame_byte_len(meta, pipe);

    // Pre-allocate a bounded pool of recycled frame buffers shared across workers.
    // Extra slot per worker accommodates the zero-copy `last_frame` reference.
    let pool_size = (workers as usize) * 3 + 2;
    let pool = BufferPool::new(pool_size, buf_len);
    let writer_pool = Arc::clone(&pool);
    let (done_tx, done_rx) = mpsc::channel::<(u32, Arc<PooledFrame>)>();

    let mut sink = FrameSink::open(meta, config, out)?;
    let start_frame = frames.start;
    let end_frame = frames.end;
    let cancel = Arc::new(AtomicBool::new(false));
    let writer_cancel = Arc::clone(&cancel);

    let writer_handle = thread::Builder::new()
        .name("gve-writer".into())
        .spawn(move || -> Result<Duration> {
            let mut expected = start_frame;
            let mut reorder: BTreeMap<u32, Arc<PooledFrame>> = BTreeMap::new();
            let mut pipe_write = Duration::ZERO;
            let mut write_err: Option<anyhow::Error> = None;

            while let Ok((idx, frame)) = done_rx.recv() {
                if write_err.is_some() {
                    drop(frame);
                    continue;
                }
                if idx == expected {
                    let t0 = Instant::now();
                    if let Err(e) = sink.write_frame(&frame.data) {
                        writer_cancel.store(true, Ordering::Relaxed);
                        writer_pool.close();
                        write_err = Some(e);
                    }
                    pipe_write += t0.elapsed();
                    drop(frame);
                    expected += 1;

                    while let Some(next_frame) = reorder.remove(&expected) {
                        let t0 = Instant::now();
                        if let Err(e) = sink.write_frame(&next_frame.data) {
                            writer_cancel.store(true, Ordering::Relaxed);
                            writer_pool.close();
                            write_err = Some(e);
                            drop(next_frame);
                            break;
                        }
                        pipe_write += t0.elapsed();
                        drop(next_frame);
                        expected += 1;
                    }
                } else {
                    reorder.insert(idx, frame);
                }
            }

            drop(reorder);
            writer_pool.close();
            let finish_res = sink.finish();
            if let Some(e) = write_err {
                return Err(e);
            }
            finish_res?;
            if expected != end_frame {
                bail!("incomplete render: wrote up to frame {expected}, expected {end_frame}");
            }
            Ok(pipe_write)
        })
        .context("spawning writer thread")?;

    let next_frame = Arc::new(AtomicU32::new(start_frame));
    let mut total_timings = Timings::default();

    let render_result: Result<()> = if workers == 1 {
        let mut renderer = Renderer::new(initial_scene)?;
        let res = renderer.run_worker_loop(
            &next_frame,
            end_frame,
            &cancel,
            pipe,
            config.pipelined_readback,
            &pool,
            &done_tx,
        );
        total_timings.accumulate(&renderer.timings);
        res
    } else {
        // Reuse `initial_scene` on worker 0 to avoid loading QuickJS twice.
        let scene_path = scene_path.to_owned();
        let mut handles = Vec::with_capacity((workers - 1) as usize);
        for worker_id in 1..workers {
            let path = scene_path.clone();
            let next_frame = Arc::clone(&next_frame);
            let cancel = Arc::clone(&cancel);
            let pool = Arc::clone(&pool);
            let done_tx = done_tx.clone();
            handles.push(
                thread::Builder::new()
                    .name(format!("gve-render-{worker_id}"))
                    .spawn(move || -> Result<Timings> {
                        let scene = Scene::load(&path)?;
                        let mut renderer = Renderer::new_isolated(scene)?;
                        renderer.run_worker_loop(
                            &next_frame,
                            end_frame,
                            &cancel,
                            pipe,
                            config.pipelined_readback,
                            &pool,
                            &done_tx,
                        )?;
                        Ok(renderer.timings)
                    })
                    .context("spawning render worker")?,
            );
        }

        // Run worker 0 on the calling thread while workers 1..N run in parallel.
        let mut first_err: Option<anyhow::Error> = None;
        match Renderer::new_isolated(initial_scene).and_then(|mut renderer| {
            renderer.run_worker_loop(
                &next_frame,
                end_frame,
                &cancel,
                pipe,
                config.pipelined_readback,
                &pool,
                &done_tx,
            )?;
            Ok(renderer.timings)
        }) {
            Ok(t) => total_timings.accumulate(&t),
            Err(e) => {
                cancel.store(true, Ordering::Relaxed);
                pool.close();
                first_err = Some(e);
            }
        }

        for handle in handles {
            match handle
                .join()
                .map_err(|_| anyhow!("render worker panicked"))?
            {
                Ok(t) => total_timings.accumulate(&t),
                Err(e) => {
                    cancel.store(true, Ordering::Relaxed);
                    pool.close();
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
            }
        }
        if let Some(e) = first_err {
            Err(e)
        } else {
            Ok(())
        }
    };

    drop(done_tx);
    let writer_res = writer_handle
        .join()
        .map_err(|_| anyhow!("writer thread panicked"))?;

    render_result?;
    total_timings.pipe_write = writer_res?;
    Ok(total_timings)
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

/// Converts BGRA (or RGBA when `is_rgba`) directly to ITU-R BT.601 limited-range YUV420p.
/// Matches FFmpeg's default `swscale` `bgra -> yuv420p` matrix.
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

#[inline(always)]
fn rgb_to_y(r: i32, g: i32, b: i32) -> u8 {
    (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8
}

#[inline(always)]
fn rgb_to_uv(r: i32, g: i32, b: i32) -> (u8, u8) {
    let u = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128) as u8;
    let v = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128) as u8;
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

    let c_yr = _mm256_set1_epi16(66);
    let c_yg = _mm256_set1_epi16(129);
    let c_yb = _mm256_set1_epi16(25);
    let c_128_256 = _mm256_set1_epi16(128);
    let c_16_256 = _mm256_set1_epi16(16);

    let c_ur = _mm_set1_epi16(-38);
    let c_ug = _mm_set1_epi16(-74);
    let c_ub = _mm_set1_epi16(112);
    let c_vr = _mm_set1_epi16(112);
    let c_vg = _mm_set1_epi16(-94);
    let c_vb = _mm_set1_epi16(-18);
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
            // Max sum = (66+129+25)*255 + 128 = 56228 <= 65535 (exact in u16).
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
}
