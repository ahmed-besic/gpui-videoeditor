//! Headless GPUI rendering: one window the size of the video, redrawn once per frame.

use std::{
    borrow::Cow,
    io::Write as _,
    ops::Range,
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail};
use gpui::{
    AnyWindowHandle, AppContext as _, BgraImage, Context, Entity, HeadlessAppContext, IntoElement,
    ParentElement as _, Render, Styled as _, Window, div, px, size,
};
use gpui_renderer_wgpu::{CosmicTextSystem, WgpuHeadlessRenderer};

use crate::{
    bridge::{self, Node},
    js::Scene,
};

const FONT: &str = "IBM Plex Sans";
const FONTS: &[&[u8]] = &[
    include_bytes!("../../../vendor/gpui/assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf"),
    include_bytes!("../../../vendor/gpui/assets/fonts/ibm-plex-sans/IBMPlexSans-SemiBold.ttf"),
];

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

#[derive(Default)]
pub struct Timings {
    pub frames: u32,
    pub js: Duration,
    pub layout_paint: Duration,
    pub gpu_readback: Duration,
    pub pipe_write: Duration,
}

impl Renderer {
    pub fn new(scene: Scene) -> Result<Self> {
        // Bundled fonts only, so output doesn't depend on the machine's fonts.
        let text_system = Arc::new(CosmicTextSystem::new_without_system_fonts(FONT));
        let mut cx = HeadlessAppContext::with_platform(text_system, Arc::new(()), || {
            Ok(Some(Box::new(WgpuHeadlessRenderer::new()?)))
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

    pub fn meta(&self) -> crate::js::Meta {
        self.scene.meta
    }

    pub fn render_frame(&mut self, t: f64) -> Result<BgraImage> {
        let start = Instant::now();
        let tree = self.scene.frame(t)?;
        let after_js = Instant::now();

        let root = self.root.clone();
        self.cx.update_window(self.window, |_, window, cx| {
            root.update(cx, |root, _| root.tree = Some(tree));
            window.refresh();
            window.draw(cx).clear(cx);
        })?;
        let after_draw = Instant::now();

        let image = self.cx.capture_screenshot(self.window)?;
        let done = Instant::now();

        let t = &mut self.timings;
        t.frames += 1;
        t.js += after_js - start;
        t.layout_paint += after_draw - after_js;
        t.gpu_readback += done - after_draw;
        Ok(image)
    }

    /// Renders `frames` and pipes raw BGRA into an ffmpeg H.264 encode.
    pub fn render_video(&mut self, frames: Range<u32>, out: &str) -> Result<()> {
        let meta = self.meta();
        let mut ffmpeg = Command::new("ffmpeg")
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "bgra",
            ])
            .args(["-s", &format!("{}x{}", meta.width, meta.height)])
            .args(["-r", &meta.fps.to_string(), "-i", "-"])
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", out])
            .stdin(Stdio::piped())
            .spawn()
            .context("spawning ffmpeg")?;
        let mut stdin = ffmpeg.stdin.take().context("ffmpeg stdin")?;
        for index in frames {
            let image = self.render_frame(f64::from(index) / f64::from(meta.fps))?;
            let start = Instant::now();
            stdin
                .write_all(image.as_bytes())
                .context("writing to ffmpeg")?;
            self.timings.pipe_write += start.elapsed();
        }
        drop(stdin);
        let status = ffmpeg.wait()?;
        if !status.success() {
            bail!("ffmpeg failed: {status}");
        }
        Ok(())
    }
}

impl Timings {
    pub fn report(&self, total: Duration) {
        let n = self.frames.max(1);
        let per = |d: Duration| d.as_secs_f64() * 1000. / f64::from(n);
        eprintln!(
            "frames={} total={:.2}s ({:.1} fps) | per frame ms: js={:.2} layout+paint={:.2} gpu+readback={:.2} pipe_write={:.2}",
            self.frames,
            total.as_secs_f64(),
            f64::from(self.frames) / total.as_secs_f64(),
            per(self.js),
            per(self.layout_paint),
            per(self.gpu_readback),
            per(self.pipe_write),
        );
    }
}
