//! Studio: a window to watch a scene while you (or an agent) edit it. It shows the exact frames
//! an export produces: a render thread draws them offscreen with the headless renderer, and the
//! window displays them as images, letterboxed. Saves anywhere in the project reload the scene
//! and repaint the current frame; failures keep the last good frame under an error overlay.
//!
//! Keys: Space play/pause, ←/→ step a frame, Home/End jump, L loop, Cmd+Q (Ctrl+Q) quit.

mod audio;
pub mod bench;
mod canvas;
mod header;
mod theme;
mod timeline;
mod transport;
mod worker;

use std::{
    cell::Cell,
    collections::VecDeque,
    path::Path,
    rc::Rc,
    sync::mpsc::{Receiver, Sender, TryRecvError},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use gpui::{
    App, Bounds, Context, FocusHandle, KeyBinding, MouseButton, MouseMoveEvent, Pixels,
    SharedString, Task, TitlebarOptions, Window, WindowBounds, WindowOptions, actions, div,
    prelude::*, px, size,
};

use self::{
    audio::Audio,
    worker::{Event, Frame, RenderThread, Want},
};
use crate::{assets, js::Meta, render};

actions!(
    studio,
    [
        PlayPause,
        StepBack,
        StepForward,
        JumpStart,
        JumpEnd,
        ToggleLoop,
        Quit
    ]
);

/// How often the window picks up rendered frames and advances the playhead.
const TICK: Duration = Duration::from_millis(16);
/// How long the header says "Reloaded" after a save.
const RELOADED: Duration = Duration::from_millis(1500);
const QUIT: &str = if cfg!(target_os = "macos") {
    "cmd-q"
} else {
    "ctrl-q"
};

/// Opens Studio on `scene`, paused `at` seconds in, and runs until its window closes.
pub fn run(scene: &Path, at: f64) -> Result<()> {
    let name: SharedString = scene
        .file_name()
        .context("the scene path has no file name")?
        .to_string_lossy()
        .into_owned()
        .into();
    let scene_path = scene.to_string_lossy();
    let project_dir = render::project_dir(&scene_path);
    let project: SharedString = std::fs::canonicalize(project_dir)
        .ok()
        .and_then(|dir| Some(dir.file_name()?.to_string_lossy().into_owned()))
        .unwrap_or_default()
        .into();
    let fonts = assets::fonts(project_dir)?;
    let render = worker::spawn(scene)?;
    let audio = Audio::open(scene);
    gpui_platform::application().run(move |cx: &mut App| {
        if let Err(e) = cx.text_system().add_fonts(fonts) {
            eprintln!("studio: loading fonts: {e:#}");
        }
        cx.bind_keys([
            KeyBinding::new("space", PlayPause, None),
            KeyBinding::new("left", StepBack, None),
            KeyBinding::new("right", StepForward, None),
            KeyBinding::new("home", JumpStart, None),
            KeyBinding::new("end", JumpEnd, None),
            KeyBinding::new("l", ToggleLoop, None),
            KeyBinding::new(QUIT, Quit, None),
        ]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        // One window: closing it quits, on macOS too.
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(name.clone()),
                ..Default::default()
            }),
            ..Default::default()
        };
        cx.open_window(options, move |window, cx| {
            cx.new(|cx| Studio::new(project, name, at, render, audio, window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    Ok(())
}

#[derive(Clone, Copy)]
enum Transport {
    Paused,
    /// Real time: the frame is wherever the clock says, so slow renders skip frames instead of
    /// drifting.
    Playing {
        since: Instant,
        from: u32,
    },
}

/// What the header says on the right.
enum Status {
    Loading,
    Failed,
    Reloaded,
    /// Frames shown in the last second, of the video's fps.
    Playing {
        shown: usize,
        fps: f64,
    },
    Watching,
}

struct Studio {
    /// The project folder's name and the scene file's.
    project: SharedString,
    name: SharedString,
    /// Where the playhead starts, in seconds.
    start: f64,
    requests: Sender<Want>,
    events: Receiver<Event>,
    /// Taken when the render thread turns out to have stopped.
    thread: Option<JoinHandle<()>>,
    audio: Option<Audio>,
    focus: FocusHandle,
    /// None until the scene first loads.
    meta: Option<Meta>,
    /// The playhead.
    frame: u32,
    transport: Transport,
    looping: bool,
    scrubbing: bool,
    /// The last good frame.
    shown: Option<Frame>,
    error: Option<SharedString>,
    /// When the scene last reloaded after a save.
    reloaded: Option<Instant>,
    sent: Option<Want>,
    /// When frames arrived during the last second of playback.
    arrivals: VecDeque<Instant>,
    /// Where the video area and the timeline were laid out, for preview size and scrubbing.
    canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    timeline_bounds: Rc<Cell<Bounds<Pixels>>>,
    _poll: Task<()>,
}

impl Studio {
    fn new(
        project: SharedString,
        name: SharedString,
        start: f64,
        render: RenderThread,
        audio: Option<Audio>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let poll = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this
                    .update_in(cx, |this, window, cx| this.tick(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            project,
            name,
            start,
            requests: render.requests,
            events: render.events,
            thread: Some(render.thread),
            audio,
            focus,
            meta: None,
            frame: 0,
            transport: Transport::Paused,
            looping: false,
            scrubbing: false,
            shown: None,
            error: None,
            reloaded: None,
            sent: None,
            arrivals: VecDeque::new(),
            canvas_bounds: Rc::default(),
            timeline_bounds: Rc::default(),
            _poll: poll,
        }
    }

    /// Takes in what the render thread sent, advances the playhead and asks for the frame to show.
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut changed = false;
        loop {
            let event = match self.events.try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    changed |= self.render_thread_stopped();
                    break;
                }
            };
            changed = true;
            match event {
                Event::Loaded(meta) => {
                    match self.meta.replace(meta) {
                        // A new fps renumbers the frames: keep the playhead's time, and re-seat
                        // the audio there.
                        None => {
                            self.frame = first_frame(self.start, meta.fps).min(last_frame(meta))
                        }
                        Some(old) if old.fps != meta.fps => {
                            self.seek(first_frame(f64::from(self.frame) / old.fps, meta.fps));
                        }
                        Some(_) => self.frame = self.frame.min(last_frame(meta)),
                    }
                    if self.shown.is_some() {
                        self.reloaded = Some(Instant::now());
                    }
                    if let Some(audio) = &self.audio {
                        audio.remix();
                    }
                }
                Event::Frame(frame) => {
                    if matches!(self.transport, Transport::Playing { .. }) {
                        self.arrivals.push_back(Instant::now());
                    }
                    if let Some(old) = self.shown.replace(frame) {
                        let _ = window.drop_image(old.image);
                    }
                    self.error = None;
                }
                Event::Failed(message) => self.error = Some(message.into()),
            }
        }
        if let (Transport::Playing { since, from }, Some(meta)) = (self.transport, self.meta) {
            let frame = from + (since.elapsed().as_secs_f64() * meta.fps) as u32;
            match frame > last_frame(meta) {
                true if self.looping => {
                    self.play_from(0);
                    changed = true;
                }
                true => {
                    self.frame = last_frame(meta);
                    self.pause();
                    changed = true;
                }
                false if frame != self.frame => {
                    self.frame = frame;
                    changed = true;
                }
                false => {}
            }
        }
        if self.reloaded.is_some_and(|at| at.elapsed() > RELOADED) {
            self.reloaded = None;
            changed = true;
        }
        while self
            .arrivals
            .front()
            .is_some_and(|at| at.elapsed() > Duration::from_secs(1))
        {
            self.arrivals.pop_front();
        }
        self.request(window);
        if changed {
            cx.notify();
        }
    }

    /// Asks for the playhead's frame: full size when still, so a paused frame is the exported
    /// frame; while moving, no bigger than it's shown.
    fn request(&mut self, window: &Window) {
        let moving = self.scrubbing || matches!(self.transport, Transport::Playing { .. });
        let scale = match (moving, self.meta) {
            (true, Some(meta)) => {
                let area = self
                    .canvas_bounds
                    .get()
                    .size
                    .map(|d| f32::from(d) * window.scale_factor());
                let fit = (area.width / meta.width as f32).min(area.height / meta.height as f32);
                // Quarter steps, so resizing the window doesn't change the size on every frame.
                ((fit * 4.).ceil() / 4.).clamp(0.25, 1.)
            }
            _ => 1.,
        };
        let want = Want {
            frame: self.frame,
            scale,
        };
        // A failed send means the thread stopped; the next tick reports why.
        if self.sent != Some(want) && self.requests.send(want).is_ok() {
            self.sent = Some(want);
        }
    }

    /// Says why the render thread stopped, once; true the first time.
    fn render_thread_stopped(&mut self) -> bool {
        let Some(thread) = self.thread.take() else {
            return false;
        };
        let reason = match thread.join() {
            Ok(()) => "it exited".to_owned(),
            Err(payload) => worker::panic_message(payload.as_ref()),
        };
        self.error = Some(format!("render thread stopped: {reason}").into());
        true
    }

    fn status(&self) -> Status {
        match (self.transport, self.meta) {
            _ if self.error.is_some() => Status::Failed,
            (_, None) => Status::Loading,
            _ if self.reloaded.is_some() => Status::Reloaded,
            (Transport::Playing { .. }, Some(meta)) => Status::Playing {
                shown: self.arrivals.len(),
                fps: meta.fps,
            },
            (Transport::Paused, Some(_)) => Status::Watching,
        }
    }

    fn playing(&self) -> bool {
        matches!(self.transport, Transport::Playing { .. })
    }

    fn toggle_loop(&mut self, cx: &mut Context<Self>) {
        self.looping = !self.looping;
        cx.notify();
    }

    fn play_from(&mut self, frame: u32) {
        let Some(meta) = self.meta else { return };
        self.frame = frame;
        self.transport = Transport::Playing {
            since: Instant::now(),
            from: frame,
        };
        self.arrivals.clear();
        if let Some(audio) = &self.audio {
            audio.play(f64::from(frame) / meta.fps);
        }
    }

    fn pause(&mut self) {
        self.transport = Transport::Paused;
        if let Some(audio) = &self.audio {
            audio.pause();
        }
    }

    /// Moves the playhead; playback continues from there.
    fn seek(&mut self, frame: u32) {
        let Some(meta) = self.meta else { return };
        let frame = frame.min(last_frame(meta));
        match self.transport {
            Transport::Playing { .. } => self.play_from(frame),
            Transport::Paused => self.frame = frame,
        }
    }

    /// Starts scrubbing from a press at `x` on the timeline.
    fn start_scrub(&mut self, x: Pixels, cx: &mut Context<Self>) {
        self.pause();
        self.scrubbing = true;
        self.scrub(x);
        cx.notify();
    }

    fn scrub(&mut self, x: Pixels) {
        let Some(meta) = self.meta else { return };
        let bounds = self.timeline_bounds.get();
        let fraction = ((x - bounds.origin.x) / bounds.size.width).clamp(0., 1.);
        self.seek((f64::from(fraction) * meta.duration * meta.fps) as u32);
    }

    fn play_pause(&mut self, _: &PlayPause, _: &mut Window, cx: &mut Context<Self>) {
        let Some(meta) = self.meta else { return };
        match self.transport {
            Transport::Playing { .. } => self.pause(),
            Transport::Paused if self.frame >= last_frame(meta) => self.play_from(0),
            Transport::Paused => self.play_from(self.frame),
        }
        cx.notify();
    }

    fn step(&mut self, delta: i64, cx: &mut Context<Self>) {
        self.pause();
        self.seek((i64::from(self.frame) + delta).max(0) as u32);
        cx.notify();
    }
}

impl Render for Studio {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::BG)
            .text_color(theme::TEXT)
            .font_family(theme::SANS)
            .text_size(px(theme::TEXT_SIZE))
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::play_pause))
            .on_action(cx.listener(|this, _: &StepBack, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &StepForward, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &JumpStart, _, cx| {
                this.seek(0);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &JumpEnd, _, cx| {
                this.seek(u32::MAX);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleLoop, _, cx| this.toggle_loop(cx)))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.scrubbing {
                    this.scrubbing = e.pressed_button == Some(MouseButton::Left);
                    this.scrub(e.position.x);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.scrubbing = false;
                    cx.notify();
                }),
            )
            .child(header::render(self))
            // A row, so a panel can sit right of the video and timeline later.
            .child(
                div().flex().flex_1().min_h_0().child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(canvas::render(self))
                        .child(transport::render(self, cx))
                        .child(timeline::render(self, cx)),
                ),
            )
    }
}

fn last_frame(meta: Meta) -> u32 {
    meta.total_frames() - 1
}

/// The first frame at or after `t` seconds, with the epsilon `Meta::total_frames` uses: 2.2 s at
/// 25 fps is frame 55, though 2.2 * 25 is 55.00000000000001.
fn first_frame(t: f64, fps: f64) -> u32 {
    (t * fps - 1e-6).ceil().max(0.) as u32
}

#[cfg(test)]
mod tests;
