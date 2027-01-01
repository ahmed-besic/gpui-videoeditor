//! `gve check`: lays out sampled frames (without reading pixels back) and reports what an agent
//! should fix, deduplicated, each with what, where and how.
//!
//! Samples: every 0.5 s, each sequence's first and last frame, and the video's last frame.
//!
//! Layout problems count for visible text, for boxes that spill out of a container with a set
//! size, and for unrotated, unscaled boxes the canvas edge cuts (except along an axis they span,
//! like a bleeding background); only the outermost box with a problem is reported. Offscreen,
//! clipped, overlap and contrast problems must stay put: seen the same way in two samples, so
//! things sliding in or out, rolling digits, reveals and fades don't count. Offscreen text also
//! counts only if no sample has it on the canvas: waiting to slide in, or staying out, is animation.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::Path,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use gpui::{Bounds, Hsla, Pixels, Rgba, px, size};
use serde::Serialize;

use crate::{
    assets::{About, Failure, Warning},
    bridge::{Measured, Paint},
    inspect::{self, Flag},
    js::{self, Meta, Scene},
    notes,
    render::{self, Renderer},
    tree::{Element, Kind, Node, Source},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    /// Not a problem: an open note from Studio.
    Info,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Problem {
    /// The scene doesn't load: syntax error, bad import, invalid meta.
    Load,
    /// The component threw.
    Runtime,
    /// A size `gve render`'s default mp4 can't encode.
    Size,
    /// The frame can't be drawn: a missing media file, a shared media key, a failed decode.
    Frame,
    /// A class or style key the renderer warned about.
    Style,
    /// A missing or unreadable image or SVG, or a font that isn't there.
    Asset,
    /// A sequence that starts after the video ends.
    Sequence,
    /// The same time rendered twice gives different trees, or fails the second time.
    Nondeterminism,
    PlaybackRate,
    RotatedClip,
    /// Audio still playing at the last frame.
    AudioCut,
    Slow,
    /// Offscreen, partly offscreen, clipped, truncated or overflowing.
    Layout(Flag),
    /// Two text blocks drawn over each other.
    Overlap,
    /// Text too close in color to what's behind it.
    Contrast,
    /// Characters no bundled or project font has.
    MissingGlyph,
    /// An open note pinned in Studio.
    Note,
    /// The notes file can't be read.
    NotesFile,
}

impl Serialize for Problem {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

impl Problem {
    fn severity(self) -> Severity {
        match self {
            Problem::Load
            | Problem::Runtime
            | Problem::Size
            | Problem::Frame
            | Problem::Sequence
            | Problem::Nondeterminism => Severity::Error,
            Problem::Note => Severity::Info,
            _ => Severity::Warning,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Problem::Load => "load",
            Problem::Runtime => "runtime",
            Problem::Size => "size",
            Problem::Frame => "frame",
            Problem::Style => "style",
            Problem::Asset => "asset",
            Problem::Sequence => "sequence",
            Problem::Nondeterminism => "nondeterminism",
            Problem::PlaybackRate => "playback-rate",
            Problem::RotatedClip => "rotated-clip",
            Problem::AudioCut => "audio-cut",
            Problem::Slow => "slow",
            Problem::Layout(flag) => flag.name(),
            Problem::Overlap => "overlap",
            Problem::Contrast => "contrast",
            Problem::MissingGlyph => "missing-glyph",
            Problem::Note => "note",
            Problem::NotesFile => "notes-file",
        }
    }

    fn fix(self) -> Option<&'static str> {
        Some(match self {
            Problem::Load | Problem::Runtime => "fix the line it points at",
            Problem::Layout(Flag::Offscreen | Flag::PartlyOffscreen) => {
                "move it inside the frame: check its position (left/top/inset, x/y, translate) and \
                 width, or make it smaller"
            }
            Problem::Layout(Flag::Clipped) => {
                "make the clipping box bigger, the content smaller, or move it out of the box"
            }
            Problem::Layout(Flag::Truncated) => "shorten the text or give it more room",
            Problem::Layout(Flag::Overflow) => {
                "give it more room or make it smaller; let text wrap (no whitespace-nowrap; \
                 min-w-0 on flex items), and don't fix the height of boxes that hold text"
            }
            Problem::Overlap => {
                "move one of them, or lay them out in a flex column/row with a gap instead of \
                 placing both absolutely; if it's intended (a toast over a header), put the \
                 class overlap-ok on the one on top"
            }
            Problem::Contrast => {
                "make the text lighter on a dark backing (or darker on a light one), or put it on \
                 a solid, more contrasting background"
            }
            Problem::MissingGlyph => {
                "draw it as an <img> or inline <svg> shapes, or put a font that has it in the \
                 project's fonts/ folder (not a COLRv1 emoji font, like Google Fonts' Noto Color \
                 Emoji: it draws blank)"
            }
            Problem::Sequence => {
                "`from` and `duration` are seconds, not frames; keep every sequence inside \
                 meta.duration"
            }
            Problem::Nondeterminism => {
                "derive everything from time: don't mutate module-level variables while rendering \
                 (counters, arrays, caches keyed by call order)"
            }
            Problem::PlaybackRate => {
                "playbackRate is constant per clip: for a speed change, cut it into two \
                 <Sequence>s with matching trimStart"
            }
            Problem::RotatedClip => {
                "clips are axis-aligned (a renderer limit): put overflow-hidden on an unrotated \
                 wrapper and rotate what's inside it"
            }
            Problem::AudioCut => {
                "fade its volume to 0 before the end, e.g. volume={interpolate(t, [end - 1, end], \
                 [v, 0], clamp)}, or end its sequence earlier"
            }
            Problem::Slow => {
                "draw repeating marks as one inline <svg>, and keep node counts down"
            }
            Problem::Note => {
                "do what it asks, then set its status to \"done\" and a one-line reply (what \
                 changed) in the notes file; never delete notes"
            }
            Problem::Size
            | Problem::Frame
            | Problem::Style
            | Problem::Asset
            | Problem::NotesFile
            | Problem::Layout(_) => return None,
        })
    }
}

/// Drawn at all: not at opacity 0, and not text in a transparent color (kept for its width).
fn visible(b: &Measured) -> bool {
    b.opacity >= 1e-3 && b.color.is_none_or(|c| c.a >= 0.05)
}

/// The flags `check` reports.
fn reported(flag: Flag) -> bool {
    matches!(
        flag,
        Flag::Offscreen | Flag::PartlyOffscreen | Flag::Clipped | Flag::Truncated | Flag::Overflow
    )
}

#[derive(Serialize)]
pub struct Item {
    pub severity: Severity,
    pub kind: Problem,
    /// Seconds: the first frame it was seen at.
    pub t: Option<f64>,
    /// A section note's end, in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until: Option<f64>,
    /// `file:line:col` of the element's JSX or the error, when known.
    pub source: Option<String>,
    /// The element's path, or an error's `file:line:col`.
    pub at: Option<String>,
    pub text: Option<String>,
    pub message: String,
    pub fix: Option<String>,
    /// A note's id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Serialize)]
pub struct Report {
    pub errors: usize,
    pub warnings: usize,
    /// Open notes.
    pub notes: usize,
    /// The sampled times, seconds.
    pub samples: Vec<f64>,
    pub items: Vec<Item>,
}

/// Where a problem is: `Item`'s `source` and `at`.
#[derive(Clone, Default)]
struct At {
    source: Option<String>,
    at: Option<String>,
}

impl At {
    /// An error's own `file:line:col`.
    fn code(location: Option<String>) -> Self {
        Self {
            source: location.clone(),
            at: location,
        }
    }

    /// An element, as `at` names it.
    fn element(source: &Option<String>, at: impl Into<String>) -> Self {
        Self {
            source: source.clone(),
            at: Some(at.into()),
        }
    }
}

/// JS plus layout per frame above this is slow (the render budget is a few ms).
const SLOW: Duration = Duration::from_millis(25);
const GRID: f64 = 0.5;
/// Missing characters named per text block: untranslated text can miss hundreds.
const MISSING_SHOWN: usize = 10;

pub fn check(scene_path: &str) -> Report {
    let mut items = Items::default();
    open_notes(scene_path, &mut items);
    let scene = match Scene::load_with_sources(scene_path) {
        Ok(scene) => scene,
        Err(e) => {
            items.push(
                Problem::Load,
                None,
                At::code(location(&format!("{e:#}"))),
                format!("{e:#}"),
            );
            return items.report(Vec::new());
        }
    };
    scene.collect_warnings();
    let again = Again::start(scene_path);
    let meta = scene.meta;
    if let Err(e) = render::check_even_size(meta) {
        items.push(
            Problem::Size,
            None,
            At::element(&None, "meta"),
            format!("{e:#}"),
        );
    }
    let project = render::project_dir(scene_path);
    let mut renderer = match Renderer::new_layout_only(meta, project) {
        Ok(renderer) => renderer,
        Err(e) => {
            items.push(Problem::Load, None, At::default(), format!("{e:#}"));
            return items.report(Vec::new());
        }
    };
    renderer.collect_warnings();
    let mut pass = Pass {
        meta,
        items,
        trees: Vec::new(),
        sightings: HashMap::new(),
        texts: Vec::new(),
        missing: Vec::new(),
        rates: HashMap::new(),
        slowest: None,
    };

    let last = meta.total_frames().saturating_sub(1);
    let mut frames: BTreeSet<u32> = (0..)
        .map(|k| frame_at(meta, f64::from(k) * GRID))
        .take_while(|&f| f <= last)
        .chain([last])
        .collect();
    let mut done = BTreeSet::new();
    // Sequences show up as frames are evaluated (nested ones only while their parent is active);
    // each one found adds its first and last frame.
    for _ in 0..3 {
        let todo: Vec<u32> = frames.difference(&done).copied().collect();
        if todo.is_empty() {
            break;
        }
        for frame in todo {
            done.insert(frame);
            if let Some(tree) = pass.sample(&scene, &mut renderer, frame) {
                for (from, duration) in windows(&tree) {
                    if from < meta.duration && duration > 0. {
                        let first = frame_at(meta, from).min(last);
                        let end = frame_at(meta, from + duration).saturating_sub(1);
                        frames.extend([first, end.clamp(first, last)]);
                    }
                }
                pass.trees.push((frame, tree));
            }
        }
    }
    let samples: Vec<f64> = done.iter().map(|&f| f64::from(f) / meta.fps).collect();
    pass.finish(again);
    pass.items.report(samples)
}

/// The scene once more, loaded on its own thread while the first one is sampled, for
/// `Pass::determinism`.
struct Again {
    /// Takes the times to render, once.
    times: mpsc::Sender<Vec<f64>>,
    /// Gives their trees, in order. Closed if the scene fails to load.
    trees: mpsc::Receiver<Result<Node>>,
}

impl Again {
    fn start(scene_path: &str) -> Self {
        let path = scene_path.to_owned();
        let (times, wanted) = mpsc::channel::<Vec<f64>>();
        let (rendered, trees) = mpsc::channel();
        thread::spawn(move || {
            let Ok(scene) = Scene::load_with_sources(path) else {
                return;
            };
            scene.collect_warnings();
            for t in wanted.recv().into_iter().flatten() {
                let _ = rendered.send(scene.frame(t));
            }
        });
        Self { times, trees }
    }
}

/// The open notes, or one warning when the notes file can't be read.
fn open_notes(scene_path: &str, items: &mut Items) {
    let all = match notes::load(Path::new(scene_path)) {
        Ok(file) => file.notes,
        Err(e) => {
            let message = format!("{e:#}");
            return items.push(Problem::NotesFile, None, At::default(), message);
        }
    };
    // Pushed directly: two notes on one element with the same words are still two notes.
    let open = all.into_iter().filter(|n| n.status == notes::Status::Open);
    items.items.extend(open.map(|n| Item {
        severity: Severity::Info,
        kind: Problem::Note,
        t: Some(n.t),
        until: n.until(),
        source: None,
        at: n.element,
        text: n.text,
        message: n.note,
        fix: Problem::Note.fix().map(str::to_owned),
        id: Some(n.id),
    }));
}

/// The first frame at or after `t` seconds.
fn frame_at(meta: Meta, t: f64) -> u32 {
    (t * meta.fps - 1e-6).ceil().max(0.) as u32
}

/// One sighting of a problem. Two sightings whose `shape`s agree within `tolerance` mean it
/// stays put.
struct Sighting {
    t: f64,
    shape: Vec<f32>,
    tolerance: Vec<f32>,
    /// Must it stay put to count?
    settles: bool,
    /// Where it is on the canvas: one problem under two paths (siblings came and went) is one.
    place: String,
    detail: String,
    text: Option<String>,
    source: Option<String>,
}

impl Sighting {
    fn matches(&self, other: &Sighting) -> bool {
        self.text == other.text
            && self
                .shape
                .iter()
                .zip(&other.shape)
                .zip(&self.tolerance)
                .all(|((a, b), tolerance)| (a - b).abs() <= *tolerance)
    }
}

/// A tolerance of 2 px plus 2% for each of `values`.
fn loose(values: &[f32]) -> Vec<f32> {
    values.iter().map(|v| 2. + 0.02 * v.abs()).collect()
}

fn rect(b: Bounds<Pixels>) -> [f32; 4] {
    [b.origin.x, b.origin.y, b.size.width, b.size.height].map(f32::from)
}

/// A text block in one sample.
struct Text {
    path: String,
    source: Option<String>,
    text: String,
    /// Visible, and at least partly on the canvas.
    on: bool,
}

impl Text {
    /// The part of the path that stays when siblings come and go: up to its sequence, or its `#id`.
    fn scope(&self) -> &str {
        let last = self.path.rfind("sequence[");
        let Some(start) = last.or(self.path.starts_with('#').then_some(0)) else {
            return "";
        };
        let end = self.path[start..].find(" > ");
        &self.path[..end.map_or(self.path.len(), |end| start + end)]
    }

    /// This text of sample `from` in sample `to`, where its path may have shifted: among equal
    /// texts from one line of JSX, the one with as many before it.
    fn find<'a>(&self, from: &[Text], to: &'a [Text]) -> Option<&'a Text> {
        let same =
            |o: &&Text| o.text == self.text && o.source == self.source && o.scope() == self.scope();
        let before = from.iter().take_while(|o| !std::ptr::eq(*o, self));
        to.iter().filter(same).nth(before.filter(same).count())
    }
}

/// Is one the other typed further (a caret may follow), or counted on?
fn continues(a: &str, b: &str) -> bool {
    let words = |s: &str| -> Vec<char> {
        s.chars()
            .filter(|c| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
            .collect()
    };
    let (a, b) = (words(a), words(b));
    let head = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    let tail = (a.iter().rev().zip(b.iter().rev()))
        .take_while(|(a, b)| a == b)
        .count();
    head + tail >= a.len().min(b.len())
}

/// Is the text that's off the canvas at `path` at `t` on it in any sample?
fn comes_on(samples: &[(f64, Vec<Text>)], path: &str, t: f64) -> bool {
    let Some((now, text)) = samples
        .iter()
        .find(|(at, _)| *at == t)
        .and_then(|(_, now)| Some((now, now.iter().find(|o| o.path == path && !o.on)?)))
    else {
        return false;
    };
    samples.iter().any(|(_, then)| match text.find(now, then) {
        Some(o) => o.on,
        // Its content changed, unless what's at its path now is another text that was elsewhere.
        None => then.iter().any(|o| {
            o.on && o.path == text.path
                && o.source == text.source
                && (o.text == text.text
                    || continues(&o.text, &text.text) && o.find(then, now).is_none())
        }),
    })
}

/// Characters no font covers in one text block, over all the frames it was seen in.
struct Missing {
    t: f64,
    path: String,
    source: Option<String>,
    layout: Bounds<Pixels>,
    text: Option<String>,
    /// Each with the first time it was seen.
    characters: Vec<(String, f64)>,
}

struct Pass {
    meta: Meta,
    items: Items,
    trees: Vec<(u32, Node)>,
    sightings: HashMap<(String, Problem), Vec<Sighting>>,
    /// Each sample's time and texts.
    texts: Vec<(f64, Vec<Text>)>,
    missing: Vec<Missing>,
    /// The first rate seen per media key, with when and what.
    rates: HashMap<String, (f64, f64)>,
    /// The slowest frame: cost, time, JS and layout.
    slowest: Option<(Duration, f64, Duration, Duration)>,
}

impl Pass {
    /// Evaluates and lays out one frame, noting what's wrong with it. The tree, if it evaluated.
    fn sample(&mut self, scene: &Scene, renderer: &mut Renderer, frame: u32) -> Option<Node> {
        let t = f64::from(frame) / self.meta.fps;
        let start = Instant::now();
        let tree = match scene.frame(t) {
            Ok(tree) => tree,
            Err(e) => {
                let (at, message) = frame_error(&e);
                self.items
                    .push(Problem::Runtime, Some(t), At::code(at), message);
                return None;
            }
        };
        let js = start.elapsed();
        self.warnings(scene.take_warnings().into_iter(), t);
        self.sequences(&tree, t);
        // Also probes the frame's media files, so that isn't timed as layout.
        self.media(&tree, renderer, t, frame + 1 == self.meta.total_frames());

        let start = Instant::now();
        let drawn = renderer.inspect(tree);
        let layout = start.elapsed();
        let tree = renderer.take_tree().expect("inspect stored the tree");
        let warnings = renderer.take_warnings();
        let boxes = match drawn {
            Ok(boxes) => boxes,
            Err(e) => {
                // `div[0] > video[0]: <video src="…">: …`: one error at the element, which
                // says it all (its warnings repeat it).
                let message = format!("{e:#}");
                let (at, message) = match message.split_once(": ") {
                    Some((at, rest)) if at.ends_with(']') || at.starts_with('#') => {
                        (Some(at.to_owned()), rest.to_owned())
                    }
                    _ => (None, message),
                };
                self.warnings(
                    warnings.into_iter().filter(|w| Some(&w.at) != at.as_ref()),
                    t,
                );
                let source = e
                    .downcast_ref::<Failure>()
                    .and_then(|failure| failure.source.clone());
                self.items
                    .push(Problem::Frame, Some(t), At { source, at }, message);
                return Some(tree);
            }
        };
        self.warnings(warnings.into_iter(), t);
        // The first frame pays for loading fonts and assets, and a video's frames for seeking
        // (renders decode sequentially).
        let mut video = false;
        visit(&tree, &mut |e| {
            video |= matches!(e.kind, Kind::Video { .. })
        });
        if frame != 0 && !video && self.slowest.is_none_or(|(cost, ..)| js + layout > cost) {
            self.slowest = Some((js + layout, t, js, layout));
        }

        self.layout(&boxes, t);
        Some(tree)
    }

    fn warnings(&mut self, warnings: impl Iterator<Item = Warning>, t: f64) {
        for warning in warnings {
            let kind = match warning.about {
                About::Style => Problem::Style,
                About::Asset => Problem::Asset,
            };
            let at = At::element(&warning.source, warning.at);
            self.items.push(kind, Some(t), at, warning.message);
        }
    }

    fn sight(&mut self, path: &str, problem: Problem, sighting: Sighting) {
        self.sightings
            .entry((path.to_owned(), problem))
            .or_default()
            .push(sighting);
    }

    /// Layout, overlap and contrast problems in one frame's boxes.
    fn layout(&mut self, boxes: &[Measured], t: f64) {
        let canvas = size(self.meta.width as f32, self.meta.height as f32);
        let issues: Vec<_> = (0..boxes.len())
            .map(|i| inspect::issues(boxes, i, canvas))
            .collect();
        let hidden = |i: usize| issues[i].iter().any(|issue| issue.flag == Flag::Hidden);
        // What's text in a box, for finding the box.
        let text_of = |i: usize| {
            boxes[i]
                .text
                .as_deref()
                .or_else(|| {
                    boxes[i + 1..]
                        .iter()
                        .find(|c| c.parent == Some(i) && c.text.is_some())
                        .and_then(|c| c.text.as_deref())
                })
                .map(|text| inspect::shorten(text, 60))
        };
        // Only the outermost box with a problem is reported: what's inside follows from it.
        let mut counted: Vec<bool> = Vec::with_capacity(boxes.len());
        let mut explained: Vec<bool> = Vec::with_capacity(boxes.len());
        for (i, b) in boxes.iter().enumerate() {
            let extent = b.ink.map_or(b.bounds, |ink| ink.union(&b.bounds));
            let inside = b.parent.is_some_and(|p| counted[p] || explained[p]);
            let mut mine = false;
            for issue in &issues[i] {
                if issue.flag == Flag::RotatedClip {
                    self.items.push(
                        Problem::RotatedClip,
                        Some(t),
                        At::element(&b.source, &b.path),
                        format!("{} {}", b.tag, issue.detail),
                    );
                }
                let flag = issue.flag;
                if !reported(flag) || !visible(b) || hidden(i) || inside {
                    continue;
                }
                let counts = match (b.tag, flag) {
                    ("sequence", _) => false,
                    ("text", _) | (_, Flag::Overflow) => true,
                    // A rotated or scaled box's corners aren't its ink.
                    (_, Flag::PartlyOffscreen) if b.warped => false,
                    (_, Flag::PartlyOffscreen) => {
                        let [x, y, w, h] = rect(extent);
                        let cut_x = x < -1. || x + w > canvas.width + 1.;
                        let cut_y = y < -1. || y + h > canvas.height + 1.;
                        let spans_x = x <= 0. && x + w >= canvas.width;
                        let spans_y = y <= 0. && y + h >= canvas.height;
                        (cut_x && !spans_x) || (cut_y && !spans_y)
                    }
                    _ => false,
                };
                if !counts {
                    continue;
                }
                mine = true;
                // Offscreen: the same layout box, painted in about the same place (a slow
                // camera move doesn't hide it; a slide does). Clipped: the same place in its clip.
                let (shape, tolerance, settles) = match flag {
                    Flag::Offscreen | Flag::PartlyOffscreen => {
                        let near = 0.05 * canvas.width.max(canvas.height);
                        let shape = [rect(b.layout), rect(extent)].concat();
                        (shape, [[1.; 4], [near; 4]].concat(), true)
                    }
                    Flag::Clipped => {
                        let [x, y, w, h] = rect(extent);
                        let [mx, my, mw, mh] = rect(b.mask);
                        let shape = vec![x - mx, y - my, w, h, mw, mh];
                        let tolerance = loose(&shape);
                        (shape, tolerance, true)
                    }
                    _ => (Vec::new(), Vec::new(), false),
                };
                let [x, y, w, h] = rect(extent).map(|v| v.round());
                self.sight(
                    &b.path,
                    Problem::Layout(flag),
                    Sighting {
                        t,
                        shape,
                        tolerance,
                        settles,
                        place: format!("{x},{y},{w},{h} {flag:?}"),
                        detail: format!("{} {}", b.tag, issue.detail),
                        text: text_of(i),
                        source: b.source.clone(),
                    },
                );
            }
            counted.push(mine);
            explained.push(inside);
        }

        for (i, b) in boxes.iter().enumerate() {
            if !b.missing.is_empty() && visible(b) && !hidden(i) {
                self.missing_glyphs(b, text_of(i), t);
            }
        }

        let all = boxes.iter().zip(&issues).filter_map(|(b, issues)| {
            Some(Text {
                path: b.path.clone(),
                source: b.source.clone(),
                text: b.text.clone()?,
                on: visible(b) && issues.iter().all(|issue| issue.flag != Flag::Offscreen),
            })
        });
        self.texts.push((t, all.collect()));

        // Visible text: drawn mostly opaque, not hidden.
        let texts: Vec<(usize, Bounds<Pixels>)> = boxes
            .iter()
            .enumerate()
            .filter(|(i, b)| b.tag == "text" && visible(b) && b.opacity > 0.5 && !hidden(*i))
            .filter_map(|(i, b)| {
                let ink = b.ink?.intersect(&b.mask);
                (ink.size.width > px(0.) && ink.size.height > px(0.)).then_some((i, ink))
            })
            .collect();

        // Overlaps, except between the two scenes of a running transition. A box's descendants
        // follow it, and the entering scene comes right after the exiting one.
        let end = |i: usize| {
            (i + 1..boxes.len())
                .find(|&k| boxes[k].parent < Some(i))
                .unwrap_or(boxes.len())
        };
        let transitions: Vec<_> = (0..boxes.len())
            .filter(|&i| boxes[i].exiting)
            .map(|exiting| (exiting..end(exiting), end(exiting)..end(end(exiting))))
            .collect();
        let changing = |i: usize, j: usize| {
            transitions
                .iter()
                .any(|(exiting, entering)| exiting.contains(&i) && entering.contains(&j))
        };
        // Nobody sees what's under an opaque background as large as the canvas: a scene that
        // starts over one still running.
        let backdrop = boxes.iter().rposition(|b| {
            let [_, _, w, h] = rect(b.bounds.intersect(&b.mask));
            b.covers
                && b.opacity >= 0.99
                && w >= canvas.width - 1.
                && h >= canvas.height - 1.
        });
        for (n, &(i, a)) in texts.iter().enumerate() {
            if Some(i) < backdrop {
                continue;
            }
            for &(j, b) in &texts[n + 1..] {
                if boxes[i].overlap_ok || boxes[j].overlap_ok || changing(i, j) {
                    continue;
                }
                let both = a.intersect(&b);
                let area = |r: Bounds<Pixels>| f32::from(r.size.width) * f32::from(r.size.height);
                // Line boxes include leading: a sliver of overlap is only leading.
                let [_, _, w, h] = rect(both);
                let small = |f: fn(Bounds<Pixels>) -> f32| f(a).min(f(b)) / 4.;
                if w < small(|r| f32::from(r.size.width))
                    || h < small(|r| f32::from(r.size.height))
                    || area(both) < 100.
                {
                    continue;
                }
                let shape = rect(both).to_vec();
                let [x, y, w, h] = rect(both).map(|v| v.round());
                self.sight(
                    &boxes[i].path,
                    Problem::Overlap,
                    Sighting {
                        t,
                        tolerance: loose(&shape),
                        shape,
                        settles: true,
                        place: format!("{x},{y},{w},{h} overlap"),
                        detail: format!(
                            "text overlaps {}{}{} by {w}×{h}px",
                            boxes[j]
                                .source
                                .as_ref()
                                .map_or(String::new(), |s| format!("{s} ")),
                            boxes[j].path,
                            text_of(j).map_or(String::new(), |t| format!(" \"{t}\"")),
                        ),
                        text: text_of(i),
                        source: boxes[i].source.clone(),
                    },
                );
            }
        }

        // Contrast against a solid background.
        for &(i, ink) in &texts {
            let b = &boxes[i];
            if b.opacity < 0.9 {
                continue;
            }
            let Some(color) = b.color.filter(|_| !b.spans_paint) else {
                continue;
            };
            let Some((ratio, background)) =
                backing(boxes, i, ink).map(|bg| (contrast(color, bg), bg))
            else {
                continue;
            };
            if ratio >= 3. {
                continue;
            }
            let shown = blend(color, background);
            self.sight(
                &b.path,
                Problem::Contrast,
                Sighting {
                    t,
                    shape: vec![ratio],
                    tolerance: vec![0.15],
                    settles: true,
                    place: format!("{} contrast", b.path),
                    detail: format!(
                        "text is hard to read: contrast {ratio:.1}:1 ({} on {}); aim for at least \
                     3:1 (4.5:1 for small text)",
                        hex(shown),
                        hex(background)
                    ),
                    text: text_of(i),
                    source: b.source.clone(),
                },
            );
        }
    }

    /// Notes the characters text block `b` has no glyphs for, under the block already seen: the
    /// same text in the same place (its path shifts when siblings come and go), or else the same
    /// path (its text may change).
    fn missing_glyphs(&mut self, b: &Measured, text: Option<String>, t: f64) {
        let position = |same: &dyn Fn(&Missing) -> bool| self.missing.iter().position(same);
        let i = position(&|m| m.layout == b.layout && m.text == text)
            .or_else(|| position(&|m| m.path == b.path));
        let i = i.unwrap_or_else(|| {
            self.missing.push(Missing {
                t,
                path: b.path.clone(),
                source: b.source.clone(),
                layout: b.layout,
                text,
                characters: Vec::new(),
            });
            self.missing.len() - 1
        });
        let characters = &mut self.missing[i].characters;
        for c in &b.missing {
            if !characters.iter().any(|(seen, _)| seen == c) {
                characters.push((c.clone(), t));
            }
        }
    }

    /// Sequences that start after the video ends: usually frames written as seconds.
    fn sequences(&mut self, tree: &Node, t: f64) {
        let duration = self.meta.duration;
        let fps = self.meta.fps;
        visit(tree, &mut |e| {
            let Kind::Sequence { name, from, .. } = &e.kind else {
                return;
            };
            if *from < duration - 1e-6 {
                return;
            }
            let as_frames = from / fps;
            let hint = if as_frames < duration {
                format!(" If {from} was meant as frames, that's {as_frames:.2}s at {fps} fps.")
            } else {
                String::new()
            };
            self.items.push(
                Problem::Sequence,
                Some(t),
                At::element(&e.source.0, format!("<Sequence name=\"{name}\">")),
                format!(
                    "\"{name}\" starts at {from}s, but the video ends at {duration}s \
                     (meta.duration), so it never shows.{hint}"
                ),
            );
        });
    }

    /// Media keys whose rate changes, and audio still playing at the last frame.
    fn media(&mut self, tree: &Node, renderer: &mut Renderer, t: f64, last: bool) {
        let mut found = Vec::new();
        visit(tree, &mut |e| match &e.kind {
            Kind::Video {
                src,
                time,
                rate,
                volume,
                muted,
                key,
            } => found.push((
                e.source.0.clone(),
                "video",
                src.clone(),
                key.clone(),
                *time,
                *rate,
                if *muted { 0. } else { *volume },
            )),
            Kind::Audio {
                src,
                time,
                rate,
                volume,
                key,
            } => found.push((
                e.source.0.clone(),
                "audio",
                src.clone(),
                key.clone(),
                *time,
                *rate,
                *volume,
            )),
            _ => {}
        });
        for (source, tag, src, key, time, rate, volume) in found {
            let at = At::element(&source, format!("<{tag} src=\"{src}\">"));
            let info = renderer.probe(&src);
            let (first, since) = *self.rates.entry(key.clone()).or_insert((rate, t));
            if (rate - first).abs() > 1e-9 {
                self.items.push(
                    Problem::PlaybackRate,
                    Some(t),
                    at.clone(),
                    format!(
                        "playbackRate changes from {first} (at {since:.2}s) to {rate}; it's \
                         read once per clip"
                    ),
                );
            }
            if !last || volume < 0.05 {
                continue;
            }
            let Some(length) = info
                .ok()
                .filter(|info| info.audio.is_some())
                .and_then(|info| info.duration)
            else {
                continue;
            };
            let cut = (length - time) / rate;
            if cut > 0.25 {
                self.items.push(
                    Problem::AudioCut,
                    Some(t),
                    at,
                    format!(
                        "still playing at volume {volume:.2} when the video ends: the last \
                         {cut:.1}s of it is cut off abruptly"
                    ),
                );
            }
        }
    }

    /// Layout problems that persist, slow frames, and nondeterminism.
    fn finish(&mut self, again: Again) {
        let texts = std::mem::take(&mut self.texts);
        // The first sighting, or for what must stay put, the first one another repeats.
        let mut found: Vec<_> = self
            .sightings
            .drain()
            .filter_map(|(key, mut seen)| {
                seen.sort_by(|a, b| a.t.total_cmp(&b.t));
                // Staying put: the same in neighboring samples (a grid step apart; frames a
                // few apart match while anything moves slowly).
                // Offscreen text that comes on: looked up once, not for each sample it waits in.
                let mut comes = None;
                let at = seen.iter().position(|s| {
                    let stays = !s.settles
                        || seen
                            .iter()
                            .any(|o| (0.25..=0.75).contains(&(o.t - s.t)) && o.matches(s));
                    if !stays || comes == Some(&s.text) {
                        return false;
                    }
                    if key.1 == Problem::Layout(Flag::Offscreen) && comes_on(&texts, &key.0, s.t) {
                        comes = Some(&s.text);
                        return false;
                    }
                    true
                })?;
                Some((key, seen.swap_remove(at)))
            })
            .collect();
        found.sort_by(|a, b| a.1.t.total_cmp(&b.1.t).then(a.0.0.cmp(&b.0.0)));
        let mut places = HashSet::new();
        found.retain(|(_, seen)| places.insert(seen.place.clone()));
        for ((path, problem), seen) in found {
            let at = At::element(&seen.source, path);
            self.items
                .push_text(problem, Some(seen.t), at, seen.text, seen.detail);
        }
        for m in std::mem::take(&mut self.missing) {
            let codes = |c: &str| {
                let codes: Vec<_> = c.chars().map(|c| format!("U+{:04X}", c as u32)).collect();
                codes.join(" ")
            };
            let mut list: Vec<_> = (m.characters.iter().take(MISSING_SHOWN))
                .map(|(c, t)| match *t == m.t {
                    true => format!("{c} ({})", codes(c)),
                    false => format!("{c} ({}) from {t:.2}s", codes(c)),
                })
                .collect();
            if let Some(more) = m.characters.len().checked_sub(MISSING_SHOWN + 1) {
                list.push(format!("and {} more", more + 1));
            }
            let message = format!(
                "text draws empty boxes: no bundled or project font has {}",
                list.join(", ")
            );
            self.items.push_text(
                Problem::MissingGlyph,
                Some(m.t),
                At::element(&m.source, m.path),
                m.text,
                message,
            );
        }
        if let Some((cost, t, js, layout)) = self.slowest
            && cost > SLOW
        {
            let ms = |d: Duration| d.as_secs_f64() * 1e3;
            self.items.push(
                Problem::Slow,
                Some(t),
                At::default(),
                format!(
                    "frames are slow: {:.1} ms at {t:.2}s (js {:.1} ms + layout {:.1} ms); \
                     aim for a few ms",
                    ms(cost),
                    ms(js),
                    ms(layout)
                ),
            );
        }
        self.determinism(again);
    }

    /// Renders the sampled times again in a fresh scene, in reverse, and compares the trees.
    fn determinism(&mut self, again: Again) {
        let mut trees = std::mem::take(&mut self.trees);
        trees.sort_by_key(|(frame, _)| std::cmp::Reverse(*frame));
        let seconds = |frame: u32| f64::from(frame) / self.meta.fps;
        let times = trees.iter().map(|(frame, _)| seconds(*frame)).collect();
        if again.times.send(times).is_err() {
            return;
        }
        const WHY: &str = "; frames may render in any order, in parallel";
        let mut differing = Vec::new();
        let mut failing = Vec::new();
        for (frame, tree) in &trees {
            let t = seconds(*frame);
            let Ok(again) = again.trees.recv() else {
                return;
            };
            match again {
                Ok(again) if again == *tree => {}
                Ok(again) => {
                    let mut path = match tree {
                        Node::Element(e) => format!("{}[0]", tag(&e.kind)),
                        Node::Text(_) => "text[0]".into(),
                    };
                    let (at, what) =
                        difference(tree, &again, &Source::default(), &mut path).unwrap_or_default();
                    differing.push((t, at, format!("{what}{WHY}")));
                }
                Err(e) => {
                    let (at, message) = frame_error(&e);
                    // Already an item when the first pass hit it too, at another time.
                    let known = |i: &Item| {
                        i.kind == Problem::Runtime
                            && i.at == at
                            && i.message.lines().next() == message.lines().next()
                    };
                    if !self.items.items.iter().any(known) {
                        failing.push((t, At::code(at), format!("{WHY}\n{message}")));
                    }
                }
            }
        }
        // One item: an error over a difference, since it names a source line.
        let (outcome, found) = match failing.is_empty() {
            true => ("gives a different frame", differing),
            false => ("fails", failing),
        };
        let others = found.len().saturating_sub(1);
        if let Some((t, at, what)) = found.into_iter().next() {
            let more = match others {
                0 => String::new(),
                n => format!(" (and {n} more)"),
            };
            self.items.push(
                Problem::Nondeterminism,
                Some(t),
                at,
                format!("rendering the sampled times in reverse {outcome} at {t:.2}s{more}{what}"),
            );
        }
    }
}

/// Calls `f` on every element of `tree`.
fn visit(node: &Node, f: &mut impl FnMut(&Element)) {
    if let Node::Element(e) = node {
        f(e);
        for child in &e.children {
            visit(child, f);
        }
    }
}

/// Every sequence window in `tree`: absolute `(from, duration)`.
fn windows(tree: &Node) -> Vec<(f64, f64)> {
    let mut found = Vec::new();
    visit(tree, &mut |e| {
        if let Kind::Sequence { from, duration, .. } = e.kind {
            found.push((from, duration));
        }
    });
    found
}

/// Where `a` and `b`, in an element at `parent`, first differ, and what differs.
fn difference(a: &Node, b: &Node, parent: &Source, path: &mut String) -> Option<(At, String)> {
    let source = match a {
        Node::Text(_) => parent,
        Node::Element(e) => &e.source,
    };
    let shown = |node: &Node| match node {
        Node::Text(text) => format!("\"{}\"", inspect::shorten(text, 40)),
        Node::Element(e) => format!("<{}>", tag(&e.kind)),
    };
    match (a, b) {
        (Node::Element(x), Node::Element(y)) if x.kind == y.kind => {
            if x.class != y.class || x.style != y.style || x.id != y.id {
                let what = if x.class != y.class {
                    format!(": class \"{}\" vs \"{}\"", x.class, y.class)
                } else {
                    format!(
                        ": style {} vs {}",
                        serde_json::Value::Object(x.style.clone()),
                        serde_json::Value::Object(y.style.clone())
                    )
                };
                return Some((At::element(&source.0, &*path), what));
            }
            if x.children.len() != y.children.len() {
                return Some((
                    At::element(&source.0, &*path),
                    format!(": {} vs {} children", x.children.len(), y.children.len()),
                ));
            }
            for (i, (p, q)) in x.children.iter().zip(&y.children).enumerate() {
                if p == q {
                    continue;
                }
                let len = path.len();
                let name = match p {
                    Node::Text(_) => "text",
                    Node::Element(e) => tag(&e.kind),
                };
                if !path.is_empty() {
                    path.push_str(" > ");
                }
                path.push_str(&format!("{name}[{i}]"));
                let found = difference(p, q, source, path);
                path.truncate(len);
                return found;
            }
            None
        }
        _ if a == b => None,
        _ => Some((
            At::element(&source.0, &*path),
            format!(": {} vs {}", shown(a), shown(b)),
        )),
    }
}

fn tag(kind: &Kind) -> &'static str {
    match kind {
        Kind::Div {} => "div",
        Kind::Span {} => "span",
        Kind::Img { .. } => "img",
        Kind::Svg { .. } => "svg",
        Kind::Video { .. } => "video",
        Kind::Audio { .. } => "audio",
        Kind::Sequence { .. } => "sequence",
    }
}

/// The innermost project source location in an error: `scene.tsx:6:84` from a stack line
/// `at Video (scene.tsx:6:84)` or a syntax error `scene.tsx:6:84: …`.
pub(crate) fn location(message: &str) -> Option<String> {
    let is_location = |s: &str| {
        let mut parts = s.rsplitn(3, ':');
        let (Some(col), Some(line), Some(file)) = (parts.next(), parts.next(), parts.next()) else {
            return false;
        };
        !file.is_empty()
            && !file.starts_with("gve:")
            && line.parse::<u32>().is_ok()
            && col.parse::<u32>().is_ok()
    };
    message.lines().find_map(|line| {
        let line = line.trim();
        if let Some(inner) = line
            .strip_suffix(')')
            .and_then(|l| l.rsplit_once('(').map(|(_, inner)| inner))
            && is_location(inner)
        {
            return Some(inner.to_owned());
        }
        if let Some(inner) = line.strip_prefix("at ")
            && is_location(inner)
        {
            return Some(inner.to_owned());
        }
        // Syntax errors: `file:line:col: message`.
        let mut parts = line.splitn(4, ':');
        let head: Vec<_> = parts.by_ref().take(3).collect();
        (head.len() == 3 && parts.next().is_some() && is_location(&head.join(":")))
            .then(|| head.join(":"))
    })
}

/// Where a frame's error points, and its message without the `frame(t=…): ` context: the item has
/// the time, so one error at many times is one item.
fn frame_error(e: &anyhow::Error) -> (Option<String>, String) {
    let message = format!("{e:#}");
    let message = match message.split_once("): ") {
        Some((head, rest)) if head.starts_with("frame(t=") => rest.to_owned(),
        _ => message,
    };
    (location(&message), message)
}

/// The fix when an error's first line says an export of `gve`, `gve/kit` or `gve/math` isn't defined.
/// Conditional: `fade` or `zoom` may be the scene's own variable.
fn missing_import(error: &str) -> Option<String> {
    let (_, error) = error.split_once("ReferenceError: ")?;
    let name = error.strip_suffix(" is not defined")?;
    let module = js::library_module(name)?;
    Some(format!(
        "if you mean gve's, import it: import {{ {name} }} from \"{module}\""
    ))
}

/// Items in the order found, each reported once.
#[derive(Default)]
struct Items {
    items: Vec<Item>,
    seen: HashSet<String>,
}

impl Items {
    fn push(&mut self, kind: Problem, t: Option<f64>, at: At, message: String) {
        self.push_text(kind, t, at, None, message);
    }

    fn push_text(
        &mut self,
        kind: Problem,
        t: Option<f64>,
        At { source, at }: At,
        text: Option<String>,
        message: String,
    ) {
        // The same problem at another time is the same problem.
        let first_line = message.lines().next().unwrap_or_default();
        let key = format!(
            "{}\0{}\0{first_line}",
            kind.name(),
            at.as_deref().unwrap_or("")
        );
        if !self.seen.insert(key) {
            return;
        }
        let fix = match kind {
            Problem::Load | Problem::Runtime => missing_import(first_line),
            _ => None,
        }
        .or_else(|| kind.fix().map(str::to_owned));
        self.items.push(Item {
            severity: kind.severity(),
            kind,
            t,
            source,
            at,
            text,
            message,
            fix,
            id: None,
            until: None,
        });
    }

    fn report(mut self, samples: Vec<f64>) -> Report {
        self.items.sort_by_key(|item| item.severity);
        let count = |severity| self.items.iter().filter(|i| i.severity == severity).count();
        Report {
            errors: count(Severity::Error),
            warnings: count(Severity::Warning),
            notes: count(Severity::Info),
            samples,
            items: self.items,
        }
    }
}

impl Report {
    /// Concise, one block per item.
    pub fn human(&self, scene_path: &str) -> String {
        let mut out = String::new();
        for item in &self.items {
            let severity = match item.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
                Severity::Info => {
                    // One line: `note[n1] t=3.20s #title "Revenue grew": the note`, or
                    // `t=3.00–5.00s` for a section.
                    let id = item.id.as_deref().unwrap_or_default();
                    let mut line = format!("note[{id}]");
                    match (item.t, item.until) {
                        (Some(t), Some(until)) => line.push_str(&format!(" t={t:.2}–{until:.2}s")),
                        (Some(t), None) => line.push_str(&format!(" t={t:.2}s")),
                        _ => {}
                    }
                    if let Some(at) = &item.at {
                        line.push_str(&format!(" {at}"));
                    }
                    if let Some(text) = &item.text {
                        line.push_str(&format!(" \"{text}\""));
                    }
                    out.push_str(&format!("{line}: {}\n", item.message.replace('\n', " ")));
                    continue;
                }
            };
            let mut head = format!("{severity}[{}]", item.kind.name());
            if let Some(t) = item.t {
                head.push_str(&format!(" t={t:.2}s"));
            }
            if let Some(source) = &item.source {
                head.push_str(&format!(" {source}"));
            }
            if let Some(at) = item.at.as_ref().filter(|_| item.at != item.source) {
                head.push_str(&format!(" {at}"));
            }
            if let Some(text) = &item.text {
                head.push_str(&format!(" \"{text}\""));
            }
            out.push_str(&head);
            out.push('\n');
            for line in item.message.lines() {
                out.push_str(&format!("  {line}\n"));
            }
            if let Some(fix) = &item.fix {
                out.push_str(&format!("  fix: {fix}\n"));
            }
        }
        let span = match (self.samples.first(), self.samples.last()) {
            (Some(a), Some(b)) => format!(" in {} frames ({a:.2}–{b:.2}s)", self.samples.len()),
            _ => String::new(),
        };
        let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
        let notes = match self.notes {
            0 => String::new(),
            n => format!(", {}", plural(n, "open note")),
        };
        out.push_str(&format!(
            "{scene_path}: {}, {}{notes}{span}\n",
            plural(self.errors, "error"),
            plural(self.warnings, "warning")
        ));
        out
    }
}

/// The solid color behind text `i`: its nearest ancestor with an opaque solid background, with
/// the translucent ones between composited over it. `None` when it can't be known: a gradient,
/// image or video on the way, no opaque background, or something else painted under the text.
fn backing(boxes: &[Measured], i: usize, ink: Bounds<Pixels>) -> Option<Hsla> {
    let mut layers = Vec::new();
    let mut at = boxes[i].parent;
    let base = loop {
        let a = &boxes[at?];
        match a.paint {
            Some(Paint::Other) => return None,
            Some(Paint::Solid(color)) if color.a >= 0.99 => break at?,
            Some(Paint::Solid(color)) => layers.push(color),
            None => {}
        }
        at = a.parent;
    };
    let is_under = |mut k: Option<usize>, ancestor: usize| {
        while let Some(j) = k {
            if j == ancestor {
                return true;
            }
            k = boxes[j].parent;
        }
        false
    };
    // Something painted between the backing and the text, under the text.
    let covered = (base + 1..i).any(|k| {
        boxes[k].paint.is_some()
            && !is_under(Some(i), k)
            && is_under(Some(k), base)
            && boxes[k].bounds.intersects(&ink)
    });
    if covered {
        return None;
    }
    let Some(Paint::Solid(mut color)) = boxes[base].paint else {
        return None;
    };
    for layer in layers.into_iter().rev() {
        color = blend(layer, color);
    }
    Some(color)
}

/// `top` composited over opaque `bottom`, in sRGB as browsers do.
fn blend(top: Hsla, bottom: Hsla) -> Hsla {
    let (t, b): (Rgba, Rgba) = (top.into(), bottom.into());
    let mix = |x: f32, y: f32| x * t.a + y * (1. - t.a);
    Rgba {
        r: mix(t.r, b.r),
        g: mix(t.g, b.g),
        b: mix(t.b, b.b),
        a: 1.,
    }
    .into()
}

/// The WCAG contrast ratio of `text` over opaque `background`.
fn contrast(text: Hsla, background: Hsla) -> f32 {
    let luminance = |c: Hsla| {
        let c: Rgba = c.into();
        let linear = |v: f32| match v <= 0.04045 {
            true => v / 12.92,
            false => ((v + 0.055) / 1.055).powf(2.4),
        };
        0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
    };
    let (a, b) = (luminance(blend(text, background)), luminance(background));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn hex(color: Hsla) -> String {
    let c: Rgba = color.into();
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
}
