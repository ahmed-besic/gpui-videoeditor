//! Studio: a window to watch a scene while you (or an agent) edit it. It shows the exact frames
//! an export produces: a render thread draws them offscreen with the headless renderer, and the
//! window displays them as images, letterboxed. Saving a file the scene uses reloads the scene
//! and repaints the current frame; failures keep the last good frame under an error overlay.
//!
//! The scene's notes (`scene.notes.json`) show as pins on the video, cards in a panel and ticks
//! on the timeline; answered ones can be accepted or reopened. A click on the paused video adds
//! one there.
//!
//! The render thread draws the video ahead while you look at a frame, so it plays at full speed
//! after a moment: a bright line under the timeline's ruler shows what's ready. After a save, the
//! frames it didn't change stay ready.
//!
//! After a save, the paused frame flashes an outline on what changed, and holding B shows the
//! frame as it was before.
//!
//! A drag across the timeline's tracks selects a section: the next note is on it, and L loops it.
//!
//! Keys: Space play/pause, ←/→ step a frame, Home/End jump, L loop, N notes panel, hold B before,
//! Esc clear the section, Cmd+Q (Ctrl+Q) quit.

mod audio;
pub mod bench;
mod canvas;
mod composer;
mod header;
mod panel;
mod ready;
mod theme;
mod timeline;
mod transport;
mod worker;

use std::{
    cell::Cell,
    collections::VecDeque,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, TryRecvError},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use gpui::{
    App, Bounds, Context, FocusHandle, KeyBinding, KeyDownEvent, KeyUpEvent, MouseButton,
    MouseMoveEvent, Pixels, Point, ScrollHandle, SharedString, Task, TitlebarOptions, Window,
    WindowBounds, WindowOptions, actions, div, prelude::*, px, size,
};

use self::{
    audio::Audio,
    composer::{Composer, NoteField},
    ready::Ready,
    worker::{Event, Frame, Mode, RenderThread, Target, Want},
};
use crate::{
    assets,
    js::Meta,
    notes::{self, Note},
    render,
    watched::Watched,
};

actions!(
    studio,
    [
        PlayPause,
        StepBack,
        StepForward,
        JumpStart,
        JumpEnd,
        ToggleLoop,
        ToggleNotes,
        ClearSection,
        Quit
    ]
);

/// How often the window picks up rendered frames and advances the playhead.
const TICK: Duration = Duration::from_millis(8);
/// How often the timeline's ready line catches up while frames are drawn ahead.
const READY_LINE: Duration = Duration::from_millis(250);
/// How long the header says "Reloaded" after a save.
const RELOADED: Duration = Duration::from_millis(1500);
/// How long the outlines on what a reload changed take to fade.
const FLASH: Duration = Duration::from_millis(1200);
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
    let fonts = assets::fonts(project_dir, &mut Watched::default())?;
    let render = worker::spawn(scene, at)?;
    let audio = Audio::open(scene);
    let scene = scene.to_path_buf();
    gpui_platform::application().run(move |cx: &mut App| {
        if let Err(e) = cx.text_system().add_fonts(fonts) {
            eprintln!("studio: loading fonts: {e:#}");
        }
        cx.bind_keys(bindings());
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
            cx.new(|cx| Studio::new(scene, project, name, at, render, audio, window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    Ok(())
}

/// Studio's keys work everywhere but in the note field, which takes them as text.
fn bindings() -> Vec<KeyBinding> {
    let studio = Some("Studio && !NoteField");
    let mut keys = vec![
        KeyBinding::new("space", PlayPause, studio),
        KeyBinding::new("left", StepBack, studio),
        KeyBinding::new("right", StepForward, studio),
        KeyBinding::new("home", JumpStart, studio),
        KeyBinding::new("end", JumpEnd, studio),
        KeyBinding::new("l", ToggleLoop, studio),
        KeyBinding::new("n", ToggleNotes, studio),
        KeyBinding::new("escape", ClearSection, studio),
        KeyBinding::new(QUIT, Quit, None),
    ];
    keys.extend(composer::bindings());
    keys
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

/// A press held on the timeline.
#[derive(Clone, Copy)]
enum Drag {
    /// On the ruler: the playhead follows the pointer.
    Scrub,
    /// Across the tracks: selects a section from the pressed frame, once the pointer leaves it.
    Select { anchor: u32, moved: bool },
}

/// Frames `from` to `to`, both shown: a selected section, or a section note's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Section {
    pub from: u32,
    pub to: u32,
}

impl Section {
    /// The section between two frames in either order; none when they're the same frame.
    fn between(a: u32, b: u32) -> Option<Self> {
        (a != b).then(|| Self {
            from: a.min(b),
            to: a.max(b),
        })
    }

    fn contains(self, frame: u32) -> bool {
        (self.from..=self.to).contains(&frame)
    }
}

/// What the header says on the right.
enum Status {
    Loading,
    Failed,
    /// B is held: the frame before the last reload shows.
    Before,
    Reloaded,
    /// Frames shown in the last second, of the video's fps.
    Playing {
        shown: usize,
        fps: f64,
    },
    Watching,
}

struct Studio {
    scene: PathBuf,
    /// The project folder's name and the scene file's.
    project: SharedString,
    name: SharedString,
    /// Where the playhead starts, in seconds.
    start: f64,
    requests: Sender<Want>,
    events: Receiver<Event>,
    /// The frames the render thread has drawn ahead.
    ready: Arc<Mutex<Ready>>,
    /// Which ones the timeline shows as ready, and when it last looked.
    ready_line: (Instant, Vec<Range<u32>>),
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
    drag: Option<Drag>,
    /// The note mark a timeline press started on: let go without dragging, it goes to the note.
    pressed_note: Option<String>,
    /// The section dragged on the timeline: notes go on it, and L loops it.
    section: Option<Section>,
    /// The last good frame.
    shown: Option<Frame>,
    /// The scene reloaded since `shown` was drawn.
    outdated: bool,
    /// B is held: show the frame as it was before the last reload, if `shown` has it.
    holding_before: bool,
    /// When the outlines on what the last reload changed appeared.
    flashed: Option<Instant>,
    error: Option<SharedString>,
    /// The frame `error` is about; None when the scene doesn't load.
    error_at: Option<u32>,
    /// When the scene last reloaded after a save.
    reloaded: Option<Instant>,
    sent: Option<Want>,
    /// When frames arrived during the last second of playback.
    arrivals: VecDeque<Instant>,
    /// Where the video area and the timeline were laid out, for preview size and scrubbing.
    canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    timeline_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The scene's notes by time; a note's number is its place here, from 1.
    notes: Vec<Note>,
    /// Why the notes file couldn't be read or written; the last good notes stay.
    notes_error: Option<SharedString>,
    show_panel: bool,
    panel_scroll: ScrollHandle,
    /// The note under the pointer, on the video, in the panel or on the timeline.
    hot: Option<String>,
    /// The note last clicked.
    selected: Option<String>,
    /// A new note being written.
    composer: Option<Composer>,
    _poll: Task<()>,
}

impl Studio {
    #[expect(
        clippy::too_many_arguments,
        reason = "the window's parts, made in `run`"
    )]
    fn new(
        scene: PathBuf,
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
        // B let go while another app has focus never reaches us: drop "before" on deactivation.
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.hold_before(false, cx);
            }
        })
        .detach();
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
            scene,
            project,
            name,
            start,
            requests: render.requests,
            events: render.events,
            ready: render.ready,
            ready_line: (Instant::now(), Vec::new()),
            thread: Some(render.thread),
            audio,
            focus,
            meta: None,
            frame: 0,
            transport: Transport::Paused,
            looping: false,
            drag: None,
            pressed_note: None,
            section: None,
            shown: None,
            outdated: false,
            holding_before: false,
            flashed: None,
            error: None,
            error_at: None,
            reloaded: None,
            sent: None,
            arrivals: VecDeque::new(),
            canvas_bounds: Rc::default(),
            timeline_bounds: Rc::default(),
            notes: Vec::new(),
            notes_error: None,
            show_panel: true,
            panel_scroll: ScrollHandle::new(),
            hot: None,
            selected: None,
            composer: None,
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
                            self.section = None;
                        }
                        Some(_) => {
                            let last = last_frame(meta);
                            self.frame = self.frame.min(last);
                            self.section = self
                                .section
                                .and_then(|s| Section::between(s.from.min(last), s.to.min(last)));
                        }
                    }
                    self.outdated = true;
                    // A frame may still fail, for another reason.
                    self.error_at = None;
                    if self.shown.is_some() {
                        self.reloaded = Some(Instant::now());
                    }
                    if let Some(audio) = &self.audio {
                        audio.remix();
                    }
                }
                Event::Frame(frame) => self.show(frame, window),
                Event::Failed(message) => {
                    self.error = Some(message.into());
                    self.error_at = None;
                }
                Event::Notes(Ok(notes)) => self.set_notes(notes),
                Event::Notes(Err(message)) => self.notes_error = Some(message.into()),
            }
        }
        if let (Transport::Playing { since, from }, Some(meta)) = (self.transport, self.meta) {
            let frame = from + (since.elapsed().as_secs_f64() * meta.fps) as u32;
            match advance(frame, self.looped(meta), last_frame(meta)) {
                Next::Wrap(start) => {
                    self.play_from(start);
                    changed = true;
                }
                Next::Stop(last) => {
                    self.frame = last;
                    self.pause();
                    changed = true;
                }
                Next::Play(frame) if frame != self.frame => {
                    self.frame = frame;
                    changed = true;
                }
                Next::Play(_) => {}
            }
        }
        if self.reloaded.is_some_and(|at| at.elapsed() > RELOADED) {
            self.reloaded = None;
            changed = true;
        }
        // Redraw every tick while the outlines fade.
        if let Some(at) = self.flashed {
            changed = true;
            if at.elapsed() > FLASH {
                self.flashed = None;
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
        changed |= self.show_ready(window);
        changed |= self.update_ready_line();
        if changed {
            cx.notify();
        }
    }

    fn show(&mut self, frame: Frame, window: &mut Window) {
        if self.playing() {
            self.arrivals.push_back(Instant::now());
        }
        // The preview of a paused frame and then its full size are one picture: a flash goes on.
        if frame.sharp {
            let flash = frame.before.as_ref().is_some_and(|b| !b.changed.is_empty());
            self.flashed = flash.then(Instant::now);
        }
        let images = |f: &Frame| {
            let before = f.before.as_ref().map(|b| b.image.clone());
            [Some(f.image.clone()), before].into_iter().flatten()
        };
        // A save that didn't change the frame shows the same image again.
        let new: Vec<_> = images(&frame).collect();
        for old in self.shown.iter().flat_map(images).filter(|i| !new.contains(i)) {
            let _ = window.drop_image(old);
        }
        self.shown = Some(frame);
        self.outdated = false;
        (self.error, self.error_at) = (None, None);
        self.settle_composer();
    }

    /// Shows the playhead's frame if it was drawn ahead and isn't up yet, or why it can't be drawn;
    /// while playing, the last one that's ready since the frame that is. True if something changed.
    fn show_ready(&mut self, window: &mut Window) -> bool {
        let up = self.shown.as_ref().filter(|_| !self.outdated);
        let from = match up.map(|f| f.index) {
            // Back from a frame that can't be drawn.
            Some(up) if up == self.frame && self.error_at.is_some_and(|at| at != up) => {
                (self.error, self.error_at) = (None, None);
                return true;
            }
            Some(up) if up == self.frame => return false,
            Some(up) if self.playing() && up < self.frame => up + 1,
            _ => self.frame,
        };
        let Some((index, found)) = ready::lock(&self.ready).latest(from..=self.frame) else {
            return false;
        };
        let drawn = found.and_then(|(picture, tracks)| {
            let image = picture.unpack().map_err(|e| format!("{e:#}"))?;
            Ok((Arc::new(image), tracks))
        });
        match drawn {
            Ok((image, tracks)) => self.show(
                Frame {
                    index,
                    sharp: false,
                    image,
                    tracks,
                    targets: Vec::new(),
                    before: None,
                },
                window,
            ),
            Err(_) if self.error_at == Some(index) => return false,
            Err(error) => (self.error, self.error_at) = (Some(error.into()), Some(index)),
        }
        true
    }

    /// Looks up which frames are ready, now and then; true if that changed.
    fn update_ready_line(&mut self) -> bool {
        let (looked, spans) = &mut self.ready_line;
        if looked.elapsed() < READY_LINE {
            return false;
        }
        *looked = Instant::now();
        let now = ready::lock(&self.ready).spans();
        let changed = *spans != now;
        *spans = now;
        changed
    }

    /// Tells the render thread where the playhead is, and the size frames show at while it moves:
    /// no bigger than the window needs. A paused frame is the exported frame, at full size.
    fn request(&mut self, window: &Window) {
        let area = self.canvas_bounds.get();
        // Before the scene loads or the window is laid out, there's no telling the size.
        let (Some(meta), false) = (self.meta, area.is_empty()) else {
            return;
        };
        let area = area.size.map(|d| f32::from(d) * window.scale_factor());
        let fit = (area.width / meta.width as f32).min(area.height / meta.height as f32);
        let want = Want {
            frame: self.frame,
            // Quarter steps, so resizing the window doesn't change the size on every frame.
            scale: ((fit * 4.).ceil() / 4.).clamp(0.25, 1.),
            mode: match (self.drag, self.transport) {
                (Some(_), _) => Mode::Scrub,
                (None, Transport::Playing { .. }) => Mode::Play,
                (None, Transport::Paused) => Mode::Still,
            },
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
            _ if self.before().is_some() => Status::Before,
            _ if self.reloaded.is_some() => Status::Reloaded,
            (Transport::Playing { .. }, Some(meta)) => Status::Playing {
                shown: self.arrivals.len(),
                fps: meta.fps,
            },
            (Transport::Paused, Some(_)) => Status::Watching,
        }
    }

    /// The frame before the last reload, while B is held and there is one.
    fn before(&self) -> Option<&worker::Before> {
        self.shown
            .as_ref()
            .and_then(|f| f.before.as_ref())
            .filter(|_| self.holding_before)
    }

    /// What the last reload changed and how strongly to outline it: from 1 when it appears,
    /// fading to 0; none while "before" shows.
    fn flash(&self) -> Option<(f32, &[Bounds<Pixels>])> {
        let at = self.flashed.filter(|_| !self.holding_before)?;
        let changed = &self.shown.as_ref()?.before.as_ref()?.changed;
        let p = at.elapsed().as_secs_f32() / FLASH.as_secs_f32();
        (p < 1.).then(|| (1. - p * p, &changed[..]))
    }

    fn hold_before(&mut self, held: bool, cx: &mut Context<Self>) {
        if self.holding_before != held {
            self.holding_before = held;
            cx.notify();
        }
    }

    fn playing(&self) -> bool {
        matches!(self.transport, Transport::Playing { .. })
    }

    fn toggle_loop(&mut self, cx: &mut Context<Self>) {
        self.looping = !self.looping;
        cx.notify();
    }

    /// The frames playback loops over while looping: the selected section, or the whole video.
    fn looped(&self, meta: Meta) -> Option<Section> {
        let whole = Section {
            from: 0,
            to: last_frame(meta),
        };
        self.looping.then(|| self.section.unwrap_or(whole))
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

    /// A press on the timeline's ruler at `x`: the playhead follows the pointer until it's let go.
    fn press_ruler(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let Some(meta) = self.meta else { return };
        self.pause();
        self.drag = Some(Drag::Scrub);
        self.seek(frame_at(x, self.timeline_bounds.get(), meta));
        cx.notify();
    }

    /// A press on the timeline's tracks at `x`: seeks to `seek` (a clip's start) or the frame
    /// under it, and a drag from there selects a section. Outside the selected section, it clears
    /// it.
    fn press_tracks(&mut self, x: Pixels, seek: Option<u32>, cx: &mut Context<Self>) {
        let Some(meta) = self.meta else { return };
        let at = frame_at(x, self.timeline_bounds.get(), meta);
        self.drag = Some(Drag::Select {
            anchor: at,
            moved: false,
        });
        if !self.section.is_some_and(|s| s.contains(at)) {
            self.section = None;
        }
        self.seek(seek.unwrap_or(at));
        cx.notify();
    }

    /// A press on a note's mark at `x`: like a press on the tracks, so a drag can start there.
    fn press_note(&mut self, id: &str, x: Pixels, cx: &mut Context<Self>) {
        self.press_tracks(x, None, cx);
        self.pressed_note = Some(id.to_owned());
    }

    /// The end of a timeline press: a press on a note's mark that didn't drag goes to the note.
    fn release(&mut self, cx: &mut Context<Self>) {
        let note = self.pressed_note.take();
        if let (Some(id), Some(Drag::Select { moved: false, .. })) = (note, self.drag) {
            self.go_to_note(&id, cx);
        }
        self.drag = None;
        cx.notify();
    }

    /// Follows the pointer at `x` while a press on the timeline is held.
    fn drag_to(&mut self, x: Pixels) {
        let (Some(drag), Some(meta)) = (self.drag, self.meta) else {
            return;
        };
        let at = frame_at(x, self.timeline_bounds.get(), meta);
        match drag {
            Drag::Scrub => self.seek(at),
            // Wiggling on the pressed frame is still a click.
            Drag::Select { anchor, moved } if moved || at != anchor => {
                // A click seeks and keeps playing; selecting a section pauses.
                self.pause();
                self.drag = Some(Drag::Select {
                    anchor,
                    moved: true,
                });
                self.section = Section::between(anchor, at);
                self.seek(self.section.map_or(anchor, |s| s.from));
            }
            Drag::Select { .. } => {}
        }
    }

    fn clear_section(&mut self, cx: &mut Context<Self>) {
        if self.section.take().is_some() {
            cx.notify();
        }
    }

    fn play_pause(&mut self, _: &PlayPause, _: &mut Window, cx: &mut Context<Self>) {
        let Some(meta) = self.meta else { return };
        match (self.transport, self.looped(meta)) {
            (Transport::Playing { .. }, _) => self.pause(),
            // Looping a section plays it, wherever the playhead is.
            (Transport::Paused, Some(s)) if !s.contains(self.frame) || self.frame == s.to => {
                self.play_from(s.from)
            }
            (Transport::Paused, _) if self.frame >= last_frame(meta) => self.play_from(0),
            (Transport::Paused, _) => self.play_from(self.frame),
        }
        cx.notify();
    }

    fn step(&mut self, delta: i64, cx: &mut Context<Self>) {
        self.pause();
        self.seek((i64::from(self.frame) + delta).max(0) as u32);
        cx.notify();
    }

    fn set_notes(&mut self, mut notes: Vec<Note>) {
        notes.sort_by(|a, b| a.t.total_cmp(&b.t));
        self.notes = notes;
        self.notes_error = None;
    }

    /// Whether `note` shows on the playhead's frame: within half a frame of its time, or in its
    /// section.
    fn on_frame(&self, note: &Note) -> bool {
        let Some(meta) = self.meta else { return false };
        let from = note_frame(note.t, meta);
        (from..=note_frame(note.until().unwrap_or(note.t), meta).max(from)).contains(&self.frame)
    }

    /// Pauses on a note's frame and marks it; a section note's section is selected.
    fn go_to_note(&mut self, id: &str, cx: &mut Context<Self>) {
        let (Some(meta), Some(note)) = (self.meta, self.notes.iter().find(|n| n.id == id)) else {
            return;
        };
        let frame = note_frame(note.t, meta);
        self.section = note
            .until()
            .and_then(|until| Section::between(frame, note_frame(until, meta)));
        self.pause();
        self.seek(frame);
        self.selected = Some(id.to_owned());
        cx.notify();
    }

    /// Marks a note and brings its card into view.
    fn show_note(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(i) = self.notes.iter().position(|n| n.id == id) {
            self.show_panel = true;
            self.panel_scroll.scroll_to_item(i);
            self.selected = Some(id.to_owned());
            cx.notify();
        }
    }

    fn hover_note(&mut self, id: &str, hovered: bool, cx: &mut Context<Self>) {
        match hovered {
            true => self.hot = Some(id.to_owned()),
            false if self.hot.as_deref() == Some(id) => self.hot = None,
            false => return,
        }
        cx.notify();
    }

    /// Accepts (removes) or reopens an answered note in the notes file.
    fn answer(&mut self, id: &str, accept: bool, cx: &mut Context<Self>) {
        let saved = match accept {
            true => notes::accept(&self.scene, id),
            false => notes::reopen(&self.scene, id),
        };
        match saved {
            Ok(saved) => self.set_notes(saved.notes),
            Err(e) => self.notes_error = Some(format!("{e:#}").into()),
        }
        cx.notify();
    }

    /// A press on the video at `at` (video px): pauses playback, or when paused opens the composer
    /// there.
    fn press_video(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        match self.transport {
            Transport::Playing { .. } => self.pause(),
            Transport::Paused => {
                let field = cx.new(|cx| NoteField::new(window, cx));
                self.composer = Some(Composer {
                    frame: self.frame,
                    // Not one the playhead has left: the note is on what's under the click.
                    section: self.section.filter(|s| s.contains(self.frame)),
                    at,
                    target: None,
                    field,
                });
                self.settle_composer();
            }
        }
        cx.notify();
    }

    /// Fixes what the open composer is on, once its frame's still is shown.
    fn settle_composer(&mut self) {
        let (Some(composer), Some(frame)) = (&mut self.composer, &self.shown) else {
            return;
        };
        if composer.target.is_none() && frame.sharp && frame.index == composer.frame {
            composer.target = Some(frame.target_at(composer.at).cloned());
        }
    }

    /// The element under the composer's click, once the still frame it was made on is shown.
    fn composing_target(&self) -> Option<&Target> {
        self.composer.as_ref()?.target.as_ref()?.as_ref()
    }

    fn close_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Appends the composer's note to the notes file and selects it; on failure the composer stays
    /// open, so the text isn't lost.
    fn save_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(composer), Some(meta)) = (&self.composer, self.meta) else {
            return;
        };
        let text = composer.field.read(cx).content.trim().to_owned();
        if text.is_empty() {
            return;
        }
        let target = self.composing_target();
        let (element, on) = (
            target.map(|t| t.path.clone()),
            target.and_then(|t| t.text.clone()),
        );
        let (t, until) = match composer.section {
            Some(s) => (seconds(s.from, meta), Some(seconds(s.to, meta))),
            None => (seconds(composer.frame, meta), None),
        };
        let (x, y) = (
            f64::from(composer.at.x).round(),
            f64::from(composer.at.y).round(),
        );
        let saved = notes::add(&self.scene, |id| Note {
            id,
            t,
            x,
            y,
            element,
            text: on,
            note: text,
            status: notes::Status::Open,
            reply: None,
            extra: until
                .map(|u| ("until".to_owned(), u.into()))
                .into_iter()
                .collect(),
        });
        match saved {
            Ok((saved, id)) => {
                self.set_notes(saved.notes);
                self.close_composer(window, cx);
                self.show_note(&id, cx);
            }
            Err(e) => {
                self.notes_error = Some(format!("{e:#}").into());
                cx.notify();
            }
        }
    }

    /// Whether a note is hovered or selected, on any of its three views.
    fn lit(&self, id: &str) -> bool {
        self.hot.as_deref() == Some(id) || self.selected.as_deref() == Some(id)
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
            .key_context("Studio")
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
            .on_action(cx.listener(|this, _: &ClearSection, _, cx| this.clear_section(cx)))
            // Held, not pressed: shows "before" until B is let go.
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "b" && !e.keystroke.modifiers.modified() {
                    this.hold_before(true, cx);
                }
            }))
            .on_key_up(cx.listener(|this, e: &KeyUpEvent, _, cx| {
                if e.keystroke.key == "b" {
                    this.hold_before(false, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleNotes, _, cx| {
                this.show_panel = !this.show_panel;
                // A hidden card can't report the pointer leaving it.
                this.hot = None;
                cx.notify();
            }))
            .on_action(
                cx.listener(|this, _: &composer::Save, window, cx| this.save_note(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &composer::Cancel, window, cx| {
                    this.close_composer(window, cx)
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.drag.is_some() {
                    // Let go outside the window: the release never reached us.
                    match e.pressed_button == Some(MouseButton::Left) {
                        true => this.drag_to(e.position.x),
                        false => this.release(cx),
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.release(cx)),
            )
            .child(header::render(self))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(canvas::render(self, cx))
                            .child(transport::render(self, cx))
                            .child(timeline::render(self, cx)),
                    )
                    .when(self.show_panel, |d| d.child(panel::render(self, cx))),
            )
    }
}

fn last_frame(meta: Meta) -> u32 {
    meta.total_frames() - 1
}

/// Where playback that has reached `frame` goes: on, back to the start of what it loops over
/// once past its end, or to a stop on the last frame.
#[derive(Debug, PartialEq)]
enum Next {
    Play(u32),
    Wrap(u32),
    Stop(u32),
}

fn advance(frame: u32, looped: Option<Section>, last: u32) -> Next {
    match looped {
        Some(s) if frame > s.to => Next::Wrap(s.from),
        _ if frame > last => Next::Stop(last),
        _ => Next::Play(frame),
    }
}

/// The frame under `x` on a timeline laid out at `bounds`: the one showing at that time, from the
/// first frame to the last.
fn frame_at(x: Pixels, bounds: Bounds<Pixels>, meta: Meta) -> u32 {
    let fraction = ((x - bounds.origin.x) / bounds.size.width).clamp(0., 1.);
    ((f64::from(fraction) * meta.duration * meta.fps) as u32).min(last_frame(meta))
}

/// A frame's time to the millisecond: what a note saves, exact enough to land on the frame.
fn seconds(frame: u32, meta: Meta) -> f64 {
    (f64::from(frame) / meta.fps * 1000.).round() / 1000.
}

/// The frame a note at `t` seconds sits on: the nearest one, so seeking to a note and showing
/// its pin always agree.
fn note_frame(t: f64, meta: Meta) -> u32 {
    ((t * meta.fps).round().max(0.) as u32).min(last_frame(meta))
}

/// The first frame at or after `t` seconds, with the epsilon `Meta::total_frames` uses: 2.2 s at
/// 25 fps is frame 55, though 2.2 * 25 is 55.00000000000001.
fn first_frame(t: f64, fps: f64) -> u32 {
    (t * fps - 1e-6).ceil().max(0.) as u32
}

#[cfg(test)]
mod tests;
