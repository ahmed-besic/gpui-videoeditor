//! The render thread. The scene (QuickJS) and the headless renderer can't leave the thread that
//! made them, so one thread owns both and turns frame requests into images: the exact frames
//! `gve frame` and `gve render` produce. It also watches the project folder and reloads on saves,
//! and the scene's notes file, which it reads again on its own without reloading the scene.
//! After a reload, a still frame comes with the one shown before it and what changed since.
//!
//! It does one thing at a time, the most useful first, and looks for requests and saves between
//! them: the frame the window waits for, that frame at full size when paused, and then the
//! frames ahead of the playhead at the preview's size, until the whole video is `ready`.

use std::{
    any::Any,
    collections::BTreeMap,
    fs,
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context as _, Result};
use gpui::{Bounds, Pixels, Point, RenderImage};

use super::{
    first_frame,
    ready::{Picture, ROOM, Ready, digest, image, lock},
};
use crate::{
    bridge::Measured,
    js::{Meta, Scene},
    notes::{self, Note},
    render::{self, Renderer},
    tree::{Element, Kind, Node},
};

/// How often files the scene actually loaded are checked for saves.
pub(super) const FAST_POLL: Duration = Duration::from_millis(10);
/// How often the rest of the project folder is scanned for added or removed files.
const FULL_POLL: Duration = Duration::from_secs(1);

/// A paused frame that takes longer than this to draw at full size shows at the preview's size
/// first.
const SLOW: Duration = Duration::from_millis(50);

/// How many seconds ahead to stay while playing; the rest of the machine is the window's then.
const AHEAD: f64 = 2.;

/// The frame the window is on, and the size it shows frames at: `scale` times the video size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Want {
    pub frame: u32,
    pub scale: f32,
    pub mode: Mode,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// Paused: also the export frame, at full size with the boxes of its elements.
    Still,
    /// Dragging the playhead: this frame, though it may be late.
    Scrub,
    /// Playing: the frames after this one, in time for their turn.
    Play,
}

pub enum Event {
    Loaded(Meta),
    /// The wanted frame, just drawn. Frames drawn ahead are in `ready` instead.
    Frame(Frame),
    /// The scene doesn't load, or the renderer panicked. The message has the file:line:col and
    /// code frame. What a frame can't be drawn for is in `ready`.
    Failed(String),
    /// The notes file at start and after each change: its notes, or why it can't be read.
    Notes(Result<Vec<Note>, String>),
}

pub struct Frame {
    pub index: u32,
    /// It's the export frame, with its targets; otherwise it's drawn at the preview's size.
    pub sharp: bool,
    pub image: Arc<RenderImage>,
    pub tracks: Vec<Track>,
    /// What a click can land on, in drawing order; only on a sharp frame.
    pub targets: Vec<Target>,
    /// Only on the first sharp frame after a reload, when it's the frame shown before it.
    pub before: Option<Before>,
}

/// The same frame as it was before the last reload, and what the reload changed on it.
pub struct Before {
    pub image: Arc<RenderImage>,
    /// Where the elements that moved, resized, changed text or appeared are now, in video px.
    pub changed: Vec<Bounds<Pixels>>,
}

/// An element or text block of a still frame, where it shows, in video px.
#[derive(Clone)]
pub struct Target {
    /// The path `inspect` and `check` print: `#title` or `div[0] > text[1]`.
    pub path: String,
    /// Its text, or its first text child's: what a note says it's on.
    pub text: Option<String>,
    /// Its box after transforms (a text block's lines), cut by its ancestors' clips.
    pub bounds: Bounds<Pixels>,
}

impl Frame {
    /// The innermost element under `point` (video px): the last one drawn there. None on empty
    /// space, or on a preview.
    pub fn target_at(&self, point: Point<Pixels>) -> Option<&Target> {
        self.targets
            .iter()
            .rev()
            .find(|t| t.bounds.contains(&point))
    }
}

/// A `sequence` marker in the frame's tree. `depth` counts the sequences around it.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub name: String,
    pub from: f64,
    pub duration: f64,
    pub depth: usize,
}

/// The running render thread. Dropping `requests` stops it.
pub struct RenderThread {
    pub requests: Sender<Want>,
    pub events: Receiver<Event>,
    /// The frames drawn so far at the preview's size.
    pub ready: Arc<Mutex<Ready>>,
    pub thread: JoinHandle<()>,
}

/// Starts the render thread, which loads the scene and draws its frame `at` seconds first.
pub fn spawn(scene: &Path, at: f64) -> Result<RenderThread> {
    let (requests, inbox) = mpsc::channel();
    let (outbox, events) = mpsc::channel();
    let ready = Arc::new(Mutex::new(Ready::new(ROOM)));
    let shared = ready.clone();
    let path = fs::canonicalize(scene).unwrap_or_else(|_| scene.to_path_buf());
    let project_path = render::project_dir(&scene.to_string_lossy()).to_path_buf();
    let project = fs::canonicalize(&project_path).unwrap_or(project_path);
    let thread = thread::Builder::new()
        .name("gve-studio-render".into())
        .spawn(move || {
            Worker {
                path,
                project,
                scene: None,
                renderers: None,
                start: at,
                want: None,
                resting: false,
                loads: 0,
                failed: None,
                last_still: None,
                sharp_took: None,
                preview_took: (Duration::ZERO, 1.),
                ready: shared,
                events: outbox,
            }
            .run(&inbox);
        })
        .context("spawning the render thread")?;
    Ok(RenderThread {
        requests,
        events,
        ready,
        thread,
    })
}

/// What a panic said, for the error overlay.
pub fn panic_message(payload: &(dyn Any + Send)) -> String {
    match (
        payload.downcast_ref::<&str>(),
        payload.downcast_ref::<String>(),
    ) {
        (Some(message), _) => (*message).to_owned(),
        (_, Some(message)) => message.clone(),
        _ => "a panic without a message".to_owned(),
    }
}

struct Worker {
    path: PathBuf,
    project: PathBuf,
    /// None until the scene loads, and after a failed reload.
    scene: Option<Scene>,
    /// Kept across reloads while the video size stays the same, so a save repaints quickly.
    /// None until the first load and after a panic: the next request starts over.
    renderers: Option<Renderers>,
    /// Where the first frame drawn is, in seconds.
    start: f64,
    /// The window's last request; None until the scene first loads.
    want: Option<Want>,
    /// There's nothing left to draw until the next request or reload.
    resting: bool,
    /// How many times the scene loaded.
    loads: u32,
    /// The last reload's error, shown at the next poll unless a file changed again by then: a
    /// save read half-written reloads when the rest lands, without flashing an error.
    failed: Option<String>,
    /// The last sharp frame drawn, for "before" after a reload; dropped while moving.
    last_still: Option<Still>,
    /// How long the last sharp frame took, and the last preview, at what scale.
    sharp_took: Option<Duration>,
    preview_took: (Duration, f32),
    ready: Arc<Mutex<Ready>>,
    events: Sender<Event>,
}

/// One for each size frames are drawn at: a renderer that changes size decodes and uploads
/// everything again.
struct Renderers {
    size: [u32; 2],
    /// Paused frames, at full size.
    sharp: Renderer,
    /// Smaller previews; made for the first one.
    preview: Option<Renderer>,
}

struct Still {
    index: u32,
    /// The `loads` it was drawn in.
    load: u32,
    /// None once an image, a font or the video's size changed: the same tree may look different.
    digest: Option<u64>,
    image: Arc<RenderImage>,
    targets: Vec<Target>,
}

impl Worker {
    fn run(&mut self, inbox: &Receiver<Want>) {
        let notes = notes::path(&self.path);
        // The notes file as last seen, and as last read.
        let mut notes_seen = stamp(&notes);
        let mut notes_read = notes_seen;
        self.send_notes();
        // The notes file is read on its own: a note never reloads the scene.
        let snapshot = |project: &Path| {
            let mut files = snapshot(project);
            files.remove(&notes);
            files
        };
        let mut files = snapshot(&self.project);
        let mut watched = Watched::new();
        watched.insert(self.path.clone(), stamp(&self.path));
        let mut fast_checked = Instant::now();
        let mut full_checked = Instant::now();
        self.guarded(|worker| worker.reload(true));
        self.sync_watched(&mut watched, &files);
        loop {
            let wait = match self.resting {
                true => FAST_POLL
                    .saturating_sub(fast_checked.elapsed())
                    .min(FULL_POLL.saturating_sub(full_checked.elapsed())),
                false => Duration::ZERO,
            };
            let wanted = match inbox.recv_timeout(wait) {
                // Only the latest frame matters: while playing, frames that are already late are
                // skipped instead of queueing up.
                Ok(want) => Some(inbox.try_iter().last().unwrap_or(want)),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            // `Some(assets)`: files changed; `assets` if anything but a script did (an image, a
            // font), so the renderer's caches start over too.
            let mut reload = None;
            let polled = fast_checked.elapsed() >= FAST_POLL;
            if full_checked.elapsed() >= FULL_POLL {
                full_checked = Instant::now();
                fast_checked = full_checked;
                let now = snapshot(&self.project);
                if now != files {
                    reload = Some(changed(&files, &now).any(|path| !is_module(path)));
                    files = now;
                    for (path, current) in watched.iter_mut() {
                        *current = files.get(path).copied().or_else(|| stamp(path));
                    }
                }
            } else if fast_checked.elapsed() >= FAST_POLL {
                fast_checked = Instant::now();
                let mut any_changed = false;
                let mut asset_changed = false;
                for (path, prev) in watched.iter_mut() {
                    let cur = stamp(path);
                    if cur != *prev {
                        any_changed = true;
                        asset_changed |= !is_module(path);
                        *prev = cur;
                        // Keep the full snapshot in sync so the next FULL_POLL doesn't re-reload.
                        match cur {
                            Some(s) => {
                                files.insert(path.clone(), s);
                            }
                            None => {
                                files.remove(path);
                            }
                        }
                    }
                }
                if any_changed {
                    reload = Some(asset_changed);
                }
            }
            // Read once a change has held still for a poll: a plain write creates the file
            // empty before writing it, and reading it then says it's malformed.
            if polled {
                let now = stamp(&notes);
                if now == notes_seen && now != notes_read {
                    notes_read = now;
                    self.send_notes();
                }
                notes_seen = now;
            }
            // Nothing changed since the reload failed, so reloading again would fail the same way.
            if polled
                && reload.is_none()
                && let Some(error) = self.failed.take()
            {
                self.send(Event::Failed(error));
            }
            if let Some(want) = wanted {
                self.request(want);
                // Nothing to draw with (after a panic): load again.
                if self.renderers.is_none() {
                    reload = Some(true);
                }
            }
            if let Some(assets) = reload {
                self.guarded(|worker| worker.reload(assets));
            }
            if !self.resting {
                self.guarded(Self::step);
                self.sync_watched(&mut watched, &files);
            }
        }
    }

    /// Updates `watched` to track the entry scene plus every module and asset currently loaded.
    /// Keeps the previous set while a reload is broken so fixing an imported file still reloads fast.
    fn sync_watched(&mut self, watched: &mut Watched, files: &Snapshot) {
        let Some(scene) = &self.scene else {
            return;
        };
        let mut next = Watched::new();
        let mut add = |p: PathBuf| {
            let p = fs::canonicalize(&p).unwrap_or(p);
            let s = watched
                .get(&p)
                .copied()
                .unwrap_or_else(|| files.get(&p).copied().or_else(|| stamp(&p)));
            next.insert(p, s);
        };
        add(self.path.clone());
        for p in scene.watched_files() {
            add(p);
        }
        if let Some(Renderers { sharp, preview, .. }) = &mut self.renderers {
            for renderer in [Some(sharp), preview.as_mut()].into_iter().flatten() {
                renderer.watched_files().into_iter().for_each(&mut add);
            }
        }
        *watched = next;
    }

    /// Runs `work`, reporting a panic like any other failure. The scene and renderer may be
    /// half-updated after one, so they're dropped and the next request loads afresh.
    fn guarded(&mut self, work: impl FnOnce(&mut Self)) {
        if let Err(payload) = panic::catch_unwind(AssertUnwindSafe(|| work(self))) {
            self.scene = None;
            self.renderers = None;
            self.resting = true;
            let message = panic_message(payload.as_ref());
            self.send(Event::Failed(format!("the renderer panicked: {message}")));
        }
    }

    fn reload(&mut self, assets: bool) {
        // An error held from an earlier attempt is stale now; a panic here reports its own.
        self.failed = None;
        // Free the old runtime before making the new one.
        self.scene = None;
        // From here on the window can't take a frame of the old scene.
        lock(&self.ready).restart(0, true);
        // Renderers keep images and fonts, so they go even if the scene doesn't load now.
        if assets {
            self.renderers = None;
        }
        let loaded = Scene::load(&self.path).and_then(|scene| {
            let size = [scene.meta.width, scene.meta.height];
            let keep = matches!(&self.renderers, Some(r) if r.size == size);
            if !keep {
                self.renderers = None;
                self.renderers = Some(Renderers {
                    size,
                    sharp: Renderer::new(scene.meta, &self.project, false)?,
                    preview: None,
                });
                if let Some(last) = &mut self.last_still {
                    last.digest = None;
                }
            }
            lock(&self.ready).restart(scene.meta.total_frames(), keep);
            Ok(scene)
        });
        match loaded {
            Ok(scene) => {
                self.want.get_or_insert(Want {
                    frame: first_frame(self.start, scene.meta.fps),
                    // Studio's default window on a 1080p video; the window says what it needs.
                    scale: 0.5,
                    mode: Mode::Still,
                });
                self.send(Event::Loaded(scene.meta));
                self.scene = Some(scene);
                self.loads += 1;
                self.failed = None;
                self.resting = false;
            }
            Err(e) => {
                self.failed = Some(format!("{e:#}"));
                self.resting = true;
            }
        }
    }

    fn request(&mut self, want: Want) {
        if self.want.is_some_and(|w| w.scale != want.scale) {
            let frames = self.scene.as_ref().map_or(0, |s| s.meta.total_frames());
            lock(&self.ready).restart(frames, false);
        }
        if want.mode != Mode::Still {
            self.last_still = None;
        }
        self.want = Some(want);
        self.resting = false;
    }

    /// Does the most useful thing left to do; rests when there's none.
    fn step(&mut self) {
        let (Some(scene), Some(want)) = (&self.scene, self.want) else {
            self.resting = true;
            return;
        };
        let total = scene.meta.total_frames();
        let frame = want.frame.min(total - 1);
        let ready = lock(&self.ready).is_ready(frame);
        let last = self.last_still.as_ref();
        let sharp = last.is_some_and(|l| l.index == frame && l.load == self.loads);
        let (at, more) = match want.mode {
            Mode::Still if !sharp => (frame, self.still(frame, want, ready)),
            Mode::Scrub if !ready => (frame, self.draw(frame, want, true)),
            mode => match self.next_ahead(frame, total, scene.meta.fps, mode) {
                Some(next) => (next, self.draw(next, want, false)),
                None => (frame, Ok(false)),
            },
        };
        let more = more.unwrap_or_else(|e| {
            lock(&self.ready).fail(at, format!("{e:#}"));
            // A frame drawn ahead that throws doesn't keep the ones after it waiting.
            at != frame
        });
        self.resting = !more;
    }

    /// The next frame to draw ahead with the playhead at `frame`, if there's one.
    fn next_ahead(&self, frame: u32, total: u32, fps: f64, mode: Mode) -> Option<u32> {
        let mut ready = lock(&self.ready);
        if mode != Mode::Play {
            let next = ready.next_missing(frame);
            if next.is_none() {
                ready.forget_old();
            }
            return next;
        }
        // Drawn now, a frame is ready when the playhead gets there, not after.
        let late = (self.preview_took.0.as_secs_f64() * fps).ceil();
        let late = late.min(AHEAD * fps) as u32;
        let next = ready.next_missing((frame + late) % total)?;
        let ahead = (next + total - frame) % total;
        (f64::from(ahead) <= AHEAD * fps).then_some(next)
    }

    /// The next picture of paused `frame`: the export frame, or a preview first if that's slow and
    /// the frame isn't up yet.
    fn still(&mut self, frame: u32, want: Want, ready: bool) -> Result<bool> {
        let (Some(scene), Some(renderers)) = (&self.scene, &self.renderers) else {
            return Ok(false);
        };
        let fps = scene.meta.fps;
        let small = preview_scale(want.scale, self.preview_took, fps) < 1.;
        // Without a GPU it's slow until it turns out not to be.
        let slow = self.sharp_took.map_or(renderers.sharp.software, |t| t > SLOW);
        if small && !ready && slow {
            let tree = scene.frame(f64::from(frame) / fps)?;
            let last = self.last_still.as_ref().and_then(|l| l.digest);
            // A save that didn't change the frame has it at full size already.
            if last != Some(digest(&tree)) {
                return self.draw(frame, want, true);
            }
        }
        self.sharpen(frame)
    }

    /// Makes `frame` ready at the preview's size, and sends it if it's the `wanted` one. False if
    /// there was no room to keep it.
    fn draw(&mut self, frame: u32, want: Want, wanted: bool) -> Result<bool> {
        let (Some(scene), Some(renderers)) = (&self.scene, &mut self.renderers) else {
            return Ok(false);
        };
        let scale = preview_scale(want.scale, self.preview_took, scene.meta.fps);
        let start = Instant::now();
        let tree = scene.frame(f64::from(frame) / scene.meta.fps)?;
        let (digest, tracks) = (digest(&tree), tracks(&tree));
        let mut drawn = None;
        if !lock(&self.ready).has_picture(digest) {
            let renderer = match &mut renderers.preview {
                _ if scale == 1. => &mut renderers.sharp,
                Some(preview) => preview,
                none => none.insert(Renderer::new(scene.meta, &self.project, false)?),
            };
            renderer.set_scale(scale);
            drawn = Some(Arc::new(image(renderer.render_frame(tree)?)));
            // The first one also makes the renderer.
            if renderer.timings.frames > 1 {
                self.preview_took = (start.elapsed(), scale);
            }
        }
        if wanted && let Some(image) = &drawn {
            self.send(Event::Frame(Frame {
                index: frame,
                sharp: false,
                image: image.clone(),
                tracks: tracks.clone(),
                targets: Vec::new(),
                before: None,
            }));
        }
        let picture = drawn.map(|image| Picture::pack(&image));
        let kept = lock(&self.ready).add(frame, digest, tracks, picture, want.frame);
        Ok(kept || wanted)
    }

    /// Sends the export frame, with its elements' boxes. The last one again if a save didn't
    /// change it.
    fn sharpen(&mut self, frame: u32) -> Result<bool> {
        let (Some(scene), Some(Renderers { sharp, .. })) = (&self.scene, &mut self.renderers)
        else {
            return Ok(false);
        };
        let tree = scene.frame(f64::from(frame) / scene.meta.fps)?;
        let (digest, tracks) = (digest(&tree), tracks(&tree));
        let (image, targets) = match &self.last_still {
            Some(last) if last.digest == Some(digest) => (last.image.clone(), last.targets.clone()),
            _ => {
                let start = Instant::now();
                let (drawn, boxes) = sharp.render_measured(tree)?;
                // The first one also gets the GPU ready.
                if sharp.timings.frames > 1 {
                    self.sharp_took = Some(start.elapsed());
                }
                (Arc::new(image(drawn)), targets(&boxes, scene.meta))
            }
        };
        let last = self.last_still.replace(Still {
            index: frame,
            load: self.loads,
            digest: Some(digest),
            image: image.clone(),
            targets: targets.clone(),
        });
        let before = last
            .filter(|l| l.index == frame && l.load != self.loads)
            .map(|l| Before {
                changed: changed_since(&l.targets, &targets)
                    .map(|t| t.bounds)
                    .collect(),
                image: l.image,
            });
        self.send(Event::Frame(Frame {
            index: frame,
            sharp: true,
            image,
            tracks,
            targets,
            before,
        }));
        Ok(true)
    }

    fn send_notes(&self) {
        let notes = notes::load(&self.path).map_err(|e| format!("{e:#}"));
        self.send(Event::Notes(notes.map(|n| n.notes)));
    }

    fn send(&self, event: Event) {
        // The window closed; the thread ends at the next `recv_timeout`.
        let _ = self.events.send(event);
    }
}

/// The scale previews draw at, after the last one took `took` at scale `at`. Where they can't be
/// drawn in real time at the window's size (`wanted`), they're at most half the video's: ready
/// sooner, and only softer while moving in a big window.
fn preview_scale(wanted: f32, (took, at): (Duration, f32), fps: f64) -> f32 {
    let full = took.mul_f32((wanted / at).powi(2));
    match full.as_secs_f64() * fps > 1. {
        true => wanted.min(0.5),
        false => wanted,
    }
}

/// The boxes a click can land on: drawn, and not the background. A box covering the whole frame
/// (the page, a sequence, a backdrop) counts as empty space.
fn targets(boxes: &[Measured], meta: Meta) -> Vec<Target> {
    let covers = |b: Bounds<Pixels>| {
        f32::from(b.left()) <= 0.5
            && f32::from(b.top()) <= 0.5
            && f32::from(b.right()) >= meta.width as f32 - 0.5
            && f32::from(b.bottom()) >= meta.height as f32 - 0.5
    };
    // A box's children follow it, so its first text child is the next box with text that names
    // it as the parent.
    let text = |i: usize| {
        boxes[i].text.clone().or_else(|| {
            boxes[i + 1..]
                .iter()
                .find(|c| c.parent == Some(i) && c.text.is_some())
                .and_then(|c| c.text.clone())
        })
    };
    boxes
        .iter()
        .enumerate()
        .filter(|(_, b)| b.opacity > 0.)
        .filter_map(|(i, b)| {
            let bounds = b.ink.unwrap_or(b.bounds).intersect(&b.mask);
            let shows = !bounds.is_empty() && !covers(b.bounds);
            shows.then(|| Target {
                path: b.path.clone(),
                text: text(i),
                bounds,
            })
        })
        .collect()
}

/// The targets of `after` that moved, resized, changed text or are new since `before`: those
/// with no box before at the same place and size with the same text. Matched by what shows, not
/// by path, because inserting an element shifts the paths of everything after it. Removed ones
/// aren't in `after`, so they're never flagged.
pub fn changed_since<'a>(
    before: &'a [Target],
    after: &'a [Target],
) -> impl Iterator<Item = &'a Target> {
    after
        .iter()
        .filter(move |t| !before.iter().any(|b| b.bounds == t.bounds && b.text == t.text))
}

/// The tree's sequence markers, outermost first.
fn tracks(tree: &Node) -> Vec<Track> {
    fn walk(node: &Node, depth: usize, out: &mut Vec<Track>) {
        let Node::Element(Element { kind, children, .. }) = node else {
            return;
        };
        let depth = match kind {
            Kind::Sequence {
                name,
                from,
                duration,
                ..
            } => {
                out.push(Track {
                    name: name.clone(),
                    from: *from,
                    duration: *duration,
                    depth,
                });
                depth + 1
            }
            _ => depth,
        };
        for child in children {
            walk(child, depth, out);
        }
    }
    let mut out = Vec::new();
    walk(tree, 0, &mut out);
    out
}

/// Modification time and size of every file in the project, by path.
type Stamp = (Option<SystemTime>, u64);
type Snapshot = BTreeMap<PathBuf, Stamp>;
type Watched = BTreeMap<PathBuf, Option<Stamp>>;

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok(), meta.len()))
}

/// Paths added, changed or removed between two snapshots.
fn changed<'a>(before: &'a Snapshot, after: &'a Snapshot) -> impl Iterator<Item = &'a PathBuf> {
    let added_or_changed = after
        .iter()
        .filter(|(path, stamp)| before.get(*path) != Some(stamp))
        .map(|(path, _)| path);
    let removed = before.keys().filter(|path| !after.contains_key(*path));
    added_or_changed.chain(removed)
}

fn snapshot(project: &Path) -> Snapshot {
    fn walk(dir: &Path, out: &mut Snapshot) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                walk(&entry.path(), out);
            } else {
                out.insert(entry.path(), (meta.modified().ok(), meta.len()));
            }
        }
    }
    let mut out = Snapshot::new();
    walk(project, &mut out);
    out
}

/// Files the scene imports as modules (the loader's extensions); a change to anything else, an
/// image or a font, also resets the renderer.
fn is_module(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e,
            "tsx" | "ts" | "jsx" | "js" | "json" | "srt" | "vtt" | "txt" | "csv" | "md"
        )
    })
}
