//! `gve inspect`: a frame's laid-out boxes as a tree, each with what's wrong with it. `gve check`
//! reports the same problems across sampled frames.

use gpui::{Bounds, Pixels, Size, point, px};
use serde::Serialize;

use crate::bridge::{Measured, Unseen};

/// What can be wrong with a box.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Flag {
    /// Entirely outside the canvas.
    Offscreen,
    PartlyOffscreen,
    /// Cut by an ancestor's `overflow-hidden`.
    Clipped,
    /// Entirely hidden by an ancestor's `overflow-hidden` (an odometer's other digits, a reveal).
    Hidden,
    /// Text drawn shorter than written (`truncate`, `line-clamp-*`).
    Truncated,
    /// Text whose lines stick out of its box or its parent's.
    Overflow,
    ZeroSize,
    /// Opacity 0, its own or an ancestor's.
    Transparent,
    /// `overflow-hidden` while rotated: it clips to the rotated box's bounds, not the box.
    RotatedClip,
}

impl Flag {
    pub fn name(self) -> &'static str {
        match self {
            Flag::Offscreen => "offscreen",
            Flag::PartlyOffscreen => "partly-offscreen",
            Flag::Clipped => "clipped",
            Flag::Hidden => "hidden",
            Flag::Truncated => "truncated",
            Flag::Overflow => "overflow",
            Flag::ZeroSize => "zero-size",
            Flag::Transparent => "transparent",
            Flag::RotatedClip => "rotated-clip",
        }
    }
}

/// A flag, and what exactly sticks out where.
pub struct Issue {
    pub flag: Flag,
    pub detail: String,
}

/// Px something may stick out by before it counts: antialiasing and subpixel layout.
const SLACK: f32 = 1.0;

/// The side `inner` sticks out of `outer` the most, and by how many px, if more than `SLACK`.
fn overhang(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> Option<(&'static str, f32)> {
    overhang_on(inner, outer, [true, true])
}

/// `overhang` along the horizontal and vertical `axes` only.
fn overhang_on(
    inner: Bounds<Pixels>,
    outer: Bounds<Pixels>,
    [x, y]: [bool; 2],
) -> Option<(&'static str, f32)> {
    [
        (x, "left", outer.left() - inner.left()),
        (x, "right", inner.right() - outer.right()),
        (y, "top", outer.top() - inner.top()),
        (y, "bottom", inner.bottom() - outer.bottom()),
    ]
    .into_iter()
    .filter(|(on, ..)| *on)
    .map(|(_, side, by)| (side, f32::from(by)))
    .filter(|(_, by)| *by > SLACK)
    .max_by(|a, b| a.1.total_cmp(&b.1))
}

/// What's wrong with `boxes[index]` on a `canvas`-sized frame.
pub fn issues(boxes: &[Measured], index: usize, canvas: Size<f32>) -> Vec<Issue> {
    let b = &boxes[index];
    let canvas = Bounds::new(point(px(0.), px(0.)), canvas.map(px));
    let extent = b.ink.map_or(b.bounds, |ink| ink.union(&b.bounds));
    let mut issues = Vec::new();
    let mut issue = |flag, detail: String| issues.push(Issue { flag, detail });
    if b.layout.size.width < px(0.5) || b.layout.size.height < px(0.5) {
        issue(Flag::ZeroSize, "has no area".into());
    }
    if b.unseen == Some(Unseen::TurnedAway) {
        issue(
            Flag::Transparent,
            "isn't drawn: its back faces the viewer (backface-hidden)".into(),
        );
    } else if b.unseen == Some(Unseen::BehindViewer) {
        issue(
            Flag::Transparent,
            "reaches behind the viewer, so it isn't measured (only what's in front is drawn)"
                .into(),
        );
    } else if b.opacity < 1e-3 {
        issue(Flag::Transparent, "has opacity 0".into());
    }
    // What an ancestor's overflow-hidden cuts off can't stick out of the canvas.
    let drawn = b
        .clipper
        .map_or(extent, |c| extent.intersect(&boxes[c].bounds));
    if !drawn.intersects(&canvas) {
        issue(
            Flag::Offscreen,
            format!(
                "is entirely outside the {}×{} canvas (at x={:.0}, y={:.0})",
                f32::from(canvas.size.width),
                f32::from(canvas.size.height),
                f32::from(extent.origin.x),
                f32::from(extent.origin.y)
            ),
        );
    } else if let Some((side, by)) = overhang(drawn, canvas) {
        issue(
            Flag::PartlyOffscreen,
            format!("sticks out {by:.0}px past the {side} edge of the canvas"),
        );
    }
    let on_canvas = extent.intersect(&canvas);
    if let Some(clipper) = b.clipper
        && extent.intersects(&canvas)
        && let Some((side, by)) = overhang(on_canvas, b.mask)
    {
        let clipper = &boxes[clipper].path;
        match on_canvas.intersects(&b.mask) {
            true => issue(
                Flag::Clipped,
                format!("is cut {by:.0}px at the {side} by the overflow-hidden on {clipper}"),
            ),
            false => issue(
                Flag::Hidden,
                format!("is hidden by the overflow-hidden on {clipper}"),
            ),
        }
    }
    if b.truncated {
        issue(
            Flag::Truncated,
            "is cut short (truncate or line-clamp)".into(),
        );
    }
    // Overflow is what spills visibly: past the clips, it's `clipped`; past the canvas,
    // offscreen. Containers are compared in layout space, so transitions, camera moves and
    // animated offsets inside a box don't count.
    if let Some(ink) = b.ink
        && ink.intersects(&b.mask)
        && let Some((side, by)) = overhang(ink.intersect(&b.mask), b.bounds)
    {
        issue(
            Flag::Overflow,
            format!("has lines sticking out {by:.0}px past the {side} of its box"),
        );
    } else if b.in_flow
        && let Some((container, side, by)) = spill(boxes, b, canvas)
    {
        issue(
            Flag::Overflow,
            format!("sticks out {by:.0}px past the {side} of {container}, which has a set size"),
        );
    }
    // A box as big as the canvas with more content than room: the content runs off the canvas.
    if b.sized.iter().any(|s| *s) && overhang(canvas, b.layout).is_none() {
        let children: Vec<_> = boxes
            .iter()
            .filter(|c| c.parent == Some(index) && c.in_flow)
            .collect();
        let room = b.content.size.map(f32::from);
        let too_big = |r: Bounds<Pixels>| {
            let [w, h] = [r.size.width, r.size.height].map(f32::from);
            [
                (b.sized[0], "wide", w, room.width),
                (b.sized[1], "tall", h, room.height),
            ]
            .into_iter()
            .filter(|(set, _, size, room)| *set && size - room > SLACK)
            .max_by(|a, b| (a.2 - a.3).total_cmp(&(b.2 - b.3)))
        };
        let one = children
            .iter()
            .find_map(|c| Some((c.path.as_str(), too_big(layout_extent(c))?)));
        let all = children
            .iter()
            .map(|c| layout_extent(c))
            .reduce(|a, c| a.union(&c))
            .and_then(too_big);
        if let Some((what, (_, dimension, size, room))) =
            one.or(all.map(|all| ("its content", all)))
        {
            issue(
                Flag::Overflow,
                format!(
                    "can't hold {what}: it's {size:.0}px {dimension} with {room:.0}px of room \
                     ({:.0}px too much), so it runs off the canvas",
                    size - room
                ),
            );
        }
    }
    if b.rotated_clip {
        issue(
            Flag::RotatedClip,
            "has overflow-hidden while rotated: it clips to the rotated box's bounds".into(),
        );
    }
    issues
}

/// A box's layout bounds with its text lines, before transforms.
fn layout_extent(b: &Measured) -> Bounds<Pixels> {
    b.ink_layout.map_or(b.layout, |ink| ink.union(&b.layout))
}

/// How far `b` spills out of the content box of the nearest ancestor with a set size (along its
/// set axes), in layout space, unless an ancestor clips or is absolutely positioned first. A
/// container as big as the canvas is left to the canvas checks.
fn spill<'a>(
    boxes: &'a [Measured],
    b: &Measured,
    canvas: Bounds<Pixels>,
) -> Option<(&'a str, &'static str, f32)> {
    let extent = layout_extent(b);
    let mut at = b.parent;
    while let Some(i) = at {
        let a = &boxes[i];
        let sized = a.sized.iter().any(|s| *s);
        // An absolutely positioned box places its content on purpose.
        if a.clips || (!a.in_flow && !sized) {
            return None;
        }
        if sized {
            if overhang(canvas, a.layout).is_none() {
                return None;
            }
            let (side, by) = overhang_on(extent, a.content, a.sized)?;
            return Some((a.path.as_str(), side, by));
        }
        at = a.parent;
    }
    None
}

/// One box of `gve inspect`'s tree.
#[derive(Serialize)]
pub struct Laid {
    pub path: String,
    /// `file:line:col` of its JSX, when known.
    pub source: Option<String>,
    #[serde(skip)]
    pub segment: String,
    pub tag: &'static str,
    pub name: Option<String>,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub text: Option<String>,
    pub flags: Vec<Flag>,
    pub children: Vec<Laid>,
}

/// `boxes` as a tree of their axis-aligned bounds after transforms, with their flags.
pub fn tree(boxes: &[Measured], canvas: Size<f32>) -> Vec<Laid> {
    let round = |v: Pixels| (f64::from(f32::from(v)) * 10.).round() / 10.;
    let mut laid: Vec<Option<Laid>> = boxes
        .iter()
        .enumerate()
        .map(|(i, b)| {
            Some(Laid {
                path: b.path.clone(),
                source: b.source.clone(),
                segment: b.segment.clone(),
                tag: b.tag,
                name: b.name.clone(),
                x: round(b.bounds.origin.x),
                y: round(b.bounds.origin.y),
                w: round(b.bounds.size.width),
                h: round(b.bounds.size.height),
                text: b.text.as_deref().map(|t| shorten(t, 80)),
                flags: issues(boxes, i, canvas).iter().map(|i| i.flag).collect(),
                children: Vec::new(),
            })
        })
        .collect();
    // Children come after their parents: attach from the end.
    let mut roots = Vec::new();
    for i in (0..boxes.len()).rev() {
        let node = laid[i].take().expect("each box is attached once");
        match boxes[i].parent {
            Some(p) => laid[p]
                .as_mut()
                .expect("parents come first")
                .children
                .insert(0, node),
            None => roots.insert(0, node),
        }
    }
    roots
}

/// `text` cut to `max` chars with an ellipsis.
pub fn shorten(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// The tree as indented lines: `segment "name" x,y w×h flags "text" source`.
pub fn print(laid: &[Laid], depth: usize, out: &mut String) {
    for b in laid {
        let mut line = format!("{}{}", "  ".repeat(depth), b.segment);
        if let Some(name) = &b.name {
            line.push_str(&format!(" \"{name}\""));
        }
        line.push_str(&format!(" {:.0},{:.0} {:.0}×{:.0}", b.x, b.y, b.w, b.h));
        for flag in &b.flags {
            line.push_str(&format!(" [{}]", flag.name()));
        }
        if let Some(text) = &b.text {
            line.push_str(&format!(" \"{}\"", shorten(text, 48)));
        }
        if let Some(source) = &b.source {
            line.push_str(&format!(" {source}"));
        }
        out.push_str(&line);
        out.push('\n');
        print(&b.children, depth + 1, out);
    }
}
