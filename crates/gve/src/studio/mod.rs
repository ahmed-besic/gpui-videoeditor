//! Studio: a window to watch a scene while you (or an agent) edit it. It shows the exact frames
//! an export produces: a render thread draws them offscreen with the headless renderer, and the
//! window displays them as images, letterboxed. Saves anywhere in the project reload the scene
//! and repaint the current frame; failures keep the last good frame under an error overlay.
//!
//! Keys: Space play/pause, ←/→ step a frame, Home/End jump, L loop, Cmd+Q (Ctrl+Q) quit.

mod audio;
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
    App, Bounds, Context, FocusHandle, Hsla, ImageSource, KeyBinding, MouseButton, MouseDownEvent,
    MouseMoveEvent, ObjectFit, Pixels, SharedString, Task, TitlebarOptions, Window, WindowBounds,
    WindowOptions, actions, canvas, div, img, prelude::*, px, relative, rgb, rgba, size,
};

use self::{
    audio::Audio,
    worker::{Event, Frame, RenderThread, Track, Want},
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
const TRACK_ROW: f32 = 18.;
const RULER: f32 = 10.;
const QUIT: &str = if cfg!(target_os = "macos") {
    "cmd-q"
} else {
    "ctrl-q"
};

/// Opens Studio on `scene` and runs until its window closes.
pub fn run(scene: &Path) -> Result<()> {
    let name: SharedString = scene
        .file_name()
        .context("the scene path has no file name")?
        .to_string_lossy()
        .into_owned()
        .into();
    let fonts = assets::fonts(render::project_dir(&scene.to_string_lossy()))?;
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
        cx.open_window(options, |window, cx| {
            cx.new(|cx| Studio::new(name, render, audio, window, cx))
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

struct Studio {
    name: SharedString,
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
        name: SharedString,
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
            name,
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
                        Some(old) if old.fps != meta.fps => {
                            self.seek(first_frame(f64::from(self.frame) / old.fps, meta.fps));
                        }
                        _ => self.frame = self.frame.min(last_frame(meta)),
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

    fn render_header(&self) -> impl IntoElement {
        let format = self.meta.map(|m| {
            format!(
                "{}×{} · {} fps · {:.2} s",
                m.width, m.height, m.fps, m.duration
            )
        });
        let fps = match (self.transport, self.meta) {
            (Transport::Playing { .. }, Some(meta)) => Some(format!(
                "{} / {} fps",
                self.arrivals.len(),
                meta.fps.round()
            )),
            _ => None,
        };
        div()
            .flex()
            .items_center()
            .gap_3()
            .h(px(36.))
            .px_4()
            .border_b_1()
            .border_color(BORDER)
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(self.name.clone()),
            )
            .children(format.map(|f| div().text_color(DIM).child(f)))
            .child(div().flex_1())
            .children(fps.map(|f| div().font_family(assets::MONO).text_color(ACCENT).child(f)))
    }

    fn render_canvas(&self) -> impl IntoElement {
        let bounds = self.canvas_bounds.clone();
        div()
            .flex_1()
            .min_h_0()
            .relative()
            .overflow_hidden()
            .bg(rgb(0x000000))
            .child(
                canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .children(self.shown.as_ref().map(|frame| {
                img(ImageSource::Render(frame.image.clone()))
                    .absolute()
                    .size_full()
                    .object_fit(ObjectFit::Contain)
            }))
            .when(self.shown.is_none() && self.error.is_none(), |d| {
                d.flex()
                    .items_center()
                    .justify_center()
                    .text_color(DIM)
                    .child("Loading…")
            })
            .children(self.error.clone().map(|message| {
                div()
                    .absolute()
                    .left_4()
                    .right_4()
                    .bottom_4()
                    .max_h(relative(0.8))
                    .overflow_hidden()
                    .p_4()
                    .rounded_md()
                    .border_1()
                    .border_color(ERROR)
                    .bg(rgba(0x1a0a0aeb))
                    .font_family(assets::MONO)
                    .text_size(px(13.))
                    .child(
                        div()
                            .text_color(ERROR)
                            .pb_2()
                            .child("Error · showing the last good frame"),
                    )
                    .child(message)
            }))
    }

    fn render_transport(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let playing = matches!(self.transport, Transport::Playing { .. });
        let (time, of) = match self.meta {
            Some(meta) => (
                format!(
                    "{:.2} s / {:.2} s",
                    f64::from(self.frame) / meta.fps,
                    meta.duration
                ),
                format!("frame {} / {}", self.frame, last_frame(meta)),
            ),
            None => Default::default(),
        };
        div()
            .flex()
            .items_center()
            .gap_3()
            .h(px(36.))
            .px_4()
            .child(
                button("play", if playing { "Pause" } else { "Play" }, playing).on_click(
                    cx.listener(|this, _, window, cx| this.play_pause(&PlayPause, window, cx)),
                ),
            )
            .child(
                button("loop", "Loop", self.looping).on_click(cx.listener(|this, _, _, cx| {
                    this.looping = !this.looping;
                    cx.notify();
                })),
            )
            .child(div().font_family(assets::MONO).child(time))
            .child(div().font_family(assets::MONO).text_color(DIM).child(of))
            .child(div().flex_1())
            .child(
                div()
                    .text_color(DIM)
                    .child("Space play · ←/→ frame · Home/End · L loop"),
            )
    }

    fn render_timeline(&self, cx: &Context<Self>) -> impl IntoElement {
        let tracks = self.shown.as_ref().map_or(&[][..], |f| &f.tracks[..]);
        let rows = tracks.iter().map(|t| t.depth + 1).max().unwrap_or(0);
        let at = self.meta.map_or(0., |m| {
            (f64::from(self.frame) / m.fps / m.duration).min(1.) as f32
        });
        let bounds = self.timeline_bounds.clone();
        div()
            .id("timeline")
            .relative()
            .mx_4()
            .mb_3()
            .h(px(RULER + 4. + TRACK_ROW * rows as f32))
            // Press anywhere but on a track to scrub.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    this.pause();
                    this.scrubbing = true;
                    this.scrub(e.position.x);
                    cx.notify();
                }),
            )
            .child(
                canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(RULER))
                    .rounded_sm()
                    .bg(PANEL)
                    .child(div().h_full().w(relative(at)).rounded_sm().bg(PLAYED)),
            )
            .children(self.meta.into_iter().flat_map(|meta| {
                tracks
                    .iter()
                    .enumerate()
                    .map(move |(i, track)| render_track(i, track, meta, cx))
            }))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(at))
                    .w(px(2.))
                    .ml(px(-1.))
                    .bg(ACCENT),
            )
    }
}

/// A sequence as a labelled bar; pressing it seeks to its start.
fn render_track(i: usize, track: &Track, meta: Meta, cx: &Context<Studio>) -> impl IntoElement {
    let start = (track.from / meta.duration).clamp(0., 1.);
    let end = ((track.from + track.duration) / meta.duration).clamp(start, 1.);
    let frame = first_frame(track.from, meta.fps);
    let color = TRACK_COLORS[i % TRACK_COLORS.len()];
    div()
        .id(i)
        .absolute()
        .top(px(RULER + 4. + TRACK_ROW * track.depth as f32))
        .h(px(TRACK_ROW - 2.))
        .left(relative(start as f32))
        .w(relative((end - start) as f32))
        .px_1()
        .overflow_hidden()
        .rounded_sm()
        .border_1()
        .border_color(rgb(color))
        .bg(rgba(color << 8 | 0x40))
        .text_size(px(11.))
        .line_height(px(TRACK_ROW - 4.))
        .whitespace_nowrap()
        .child(track.name.clone())
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.seek(frame);
                cx.notify();
            }),
        )
}

impl Render for Studio {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(BG)
            .text_color(TEXT)
            .font_family(assets::SANS)
            .text_size(px(13.))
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
            .on_action(cx.listener(|this, _: &ToggleLoop, _, cx| {
                this.looping = !this.looping;
                cx.notify();
            }))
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
            .child(self.render_header())
            .child(self.render_canvas())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .border_t_1()
                    .border_color(BORDER)
                    .child(self.render_transport(cx))
                    .child(self.render_timeline(cx)),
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

fn button(id: &'static str, label: &'static str, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_3()
        .py_0p5()
        .rounded_md()
        .border_1()
        .border_color(if active { ACCENT } else { BORDER })
        .text_color(if active { ACCENT } else { TEXT })
        .hover(|s| s.bg(PANEL))
        .cursor_pointer()
        .child(label)
}

const BG: Hsla = Hsla {
    h: 240. / 360.,
    s: 0.08,
    l: 0.05,
    a: 1.,
};
const PANEL: Hsla = Hsla {
    h: 240. / 360.,
    s: 0.06,
    l: 0.11,
    a: 1.,
};
const BORDER: Hsla = Hsla {
    h: 240. / 360.,
    s: 0.06,
    l: 0.16,
    a: 1.,
};
const TEXT: Hsla = Hsla {
    h: 240. / 360.,
    s: 0.05,
    l: 0.90,
    a: 1.,
};
const DIM: Hsla = Hsla {
    h: 240. / 360.,
    s: 0.04,
    l: 0.50,
    a: 1.,
};
const ACCENT: Hsla = Hsla {
    h: 199. / 360.,
    s: 0.89,
    l: 0.60,
    a: 1.,
};
const PLAYED: Hsla = Hsla {
    h: 199. / 360.,
    s: 0.6,
    l: 0.3,
    a: 1.,
};
const ERROR: Hsla = Hsla {
    h: 0.,
    s: 0.91,
    l: 0.71,
    a: 1.,
};
/// Track bar outlines (0xRRGGBB); fills are the same at 25%.
const TRACK_COLORS: [u32; 4] = [0x38bdf8, 0xa78bfa, 0x34d399, 0xfbbf24];

#[cfg(test)]
mod tests;
