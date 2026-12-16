//! The render thread. The scene (QuickJS) and the headless renderer can't leave the thread that
//! made them, so one thread owns both and turns frame requests into images: the exact frames
//! `gve frame` and `gve render` produce. It also watches the project folder and reloads on saves.

use std::{
    any::Any,
    collections::BTreeMap,
    fs,
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context as _, Result};
use gpui::{ImageFrame, RenderImage};

use crate::{
    js::{Meta, Scene},
    render::{self, Renderer},
    tree::{Element, Kind, Node},
};

/// How often the project folder is checked for saved files.
const POLL: Duration = Duration::from_millis(25);

/// A frame to render, rasterized at `scale` times the video size (1.0 is the export frame).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Want {
    pub frame: u32,
    pub scale: f32,
}

pub enum Event {
    Loaded(Meta),
    Frame(Frame),
    /// A load or render failed, or panicked. The message has the file:line:col and code frame.
    Failed(String),
}

pub struct Frame {
    pub image: Arc<RenderImage>,
    pub tracks: Vec<Track>,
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
    pub thread: JoinHandle<()>,
}

/// Starts the render thread, which loads the scene first.
pub fn spawn(scene: &Path) -> Result<RenderThread> {
    let (requests, inbox) = mpsc::channel();
    let (outbox, events) = mpsc::channel();
    let path = scene.to_path_buf();
    let project = render::project_dir(&scene.to_string_lossy()).to_path_buf();
    let thread = thread::Builder::new()
        .name("gve-studio-render".into())
        .spawn(move || {
            Worker {
                path,
                project,
                scene: None,
                renderer: None,
                want: Want {
                    frame: 0,
                    scale: 1.0,
                },
                events: outbox,
            }
            .run(&inbox);
        })
        .context("spawning the render thread")?;
    Ok(RenderThread {
        requests,
        events,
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
    renderer: Option<(Renderer, [u32; 2])>,
    /// The last requested frame, re-rendered after a reload.
    want: Want,
    events: Sender<Event>,
}

impl Worker {
    fn run(&mut self, inbox: &Receiver<Want>) {
        let mut files = snapshot(&self.project);
        let mut checked = Instant::now();
        self.guarded(|worker| {
            worker.reload(true);
            worker.render();
        });
        loop {
            let wait = POLL.saturating_sub(checked.elapsed());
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
            if checked.elapsed() >= POLL {
                checked = Instant::now();
                let now = snapshot(&self.project);
                if now != files {
                    reload = Some(changed(&files, &now).any(|path| !is_module(path)));
                    files = now;
                }
            }
            if let Some(want) = wanted {
                self.want = want;
                // Nothing to draw with (after a panic): load again.
                if self.renderer.is_none() {
                    reload = Some(true);
                }
            }
            if wanted.is_some() || reload.is_some() {
                self.guarded(|worker| {
                    if let Some(assets) = reload {
                        worker.reload(assets);
                    }
                    worker.render();
                });
            }
        }
    }

    /// Runs `work`, reporting a panic like any other failure. The scene and renderer may be
    /// half-updated after one, so they're dropped and the next request loads afresh.
    fn guarded(&mut self, work: impl FnOnce(&mut Self)) {
        if let Err(payload) = panic::catch_unwind(AssertUnwindSafe(|| work(self))) {
            self.scene = None;
            self.renderer = None;
            let message = panic_message(payload.as_ref());
            self.send(Event::Failed(format!("the renderer panicked: {message}")));
        }
    }

    fn reload(&mut self, assets: bool) {
        // Free the old runtime before making the new one.
        self.scene = None;
        let loaded = Scene::load(&self.path).and_then(|scene| {
            let size = [scene.meta.width, scene.meta.height];
            match &mut self.renderer {
                Some((renderer, old_size)) if !assets => {
                    if *old_size != size {
                        renderer.resize(size[0], size[1], self.want.scale)?;
                        *old_size = size;
                    }
                }
                _ => {
                    self.renderer = None;
                    self.renderer = Some((Renderer::new(scene.meta, &self.project, false)?, size));
                }
            }
            Ok(scene)
        });
        match loaded {
            Ok(scene) => {
                self.send(Event::Loaded(scene.meta));
                self.scene = Some(scene);
            }
            Err(e) => self.send(Event::Failed(format!("{e:#}"))),
        }
    }

    fn render(&mut self) {
        let (Some(scene), Some((renderer, _))) = (&self.scene, &mut self.renderer) else {
            return;
        };
        let index = self.want.frame.min(scene.meta.total_frames() - 1);
        let rendered = (|| {
            let tree = scene.frame(f64::from(index) / scene.meta.fps)?;
            let tracks = tracks(&tree);
            renderer.set_scale(self.want.scale);
            let image = ImageFrame {
                image: renderer.render_frame(tree)?,
                delay: Duration::ZERO,
            };
            anyhow::Ok(Frame {
                image: Arc::new(RenderImage::from_frames([image])),
                tracks,
            })
        })();
        self.send(match rendered {
            Ok(frame) => Event::Frame(frame),
            Err(e) => Event::Failed(format!("{e:#}")),
        });
    }

    fn send(&self, event: Event) {
        // The window closed; the thread ends at the next `recv_timeout`.
        let _ = self.events.send(event);
    }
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
type Snapshot = BTreeMap<PathBuf, (Option<SystemTime>, u64)>;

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
