//! The timeline: a ruler in seconds, sequences as clips, a tick per note, and the playhead.
//! Press the ruler to scrub. Press the tracks to seek (a clip to its start, a tick to its note),
//! or drag across them to select a section, which shows as a band (the transport says its times).

use std::ops::Range;

use gpui::{Context, MouseButton, MouseDownEvent, canvas, div, prelude::*, px, relative};

use super::{Section, Studio, first_frame, theme, worker::Track};
use crate::{
    js::Meta,
    notes::{Note, Status},
};

const RULER: f32 = 22.;
const ROW: f32 = 24.;
const CLIP: f32 = 20.;
/// The lane under the clips with a tick per note.
const NOTES: f32 = 14.;
/// A section note's bar, and the step between bars of overlapping sections.
const BAR: f32 = 3.;
const BAR_STEP: f32 = 4.;
/// Overlapping section bars stack this deep in the lane; deeper ones share the last row.
const BAR_ROWS: usize = 3;
/// The least room between two ruler labels.
const LABEL_ROOM: f32 = 56.;

pub fn render(studio: &Studio, cx: &Context<Studio>) -> impl IntoElement {
    let tracks = studio.shown.as_ref().map_or(&[][..], |f| &f.tracks[..]);
    let rows = tracks.iter().map(|t| t.depth + 1).max().unwrap_or(1);
    let at = studio.meta.map_or(0., |m| {
        (f64::from(studio.frame) / m.fps / m.duration).min(1.) as f32
    });
    let bounds = studio.timeline_bounds.clone();
    let width = f32::from(bounds.get().size.width);
    div().flex_none().px(px(theme::GUTTER)).pb_2().child(
        div()
            .id("timeline")
            .relative()
            .h(px(RULER + ROW * rows as f32 + NOTES))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    let top = this.timeline_bounds.get().origin.y;
                    match e.position.y < top + px(RULER) {
                        true => this.press_ruler(e.position.x, cx),
                        false => this.press_tracks(e.position.x, None, cx),
                    }
                }),
            )
            .child(
                canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .children(studio.meta.map(|meta| ruler(meta.duration, width)))
            .children(studio.meta.into_iter().flat_map(|meta| {
                let spans = studio.ready_line.1.iter().cloned();
                spans.map(move |span| ready(span, meta))
            }))
            .children(studio.meta.into_iter().flat_map(move |meta| {
                tracks
                    .iter()
                    .enumerate()
                    .map(move |(i, track)| clip(i, track, meta, cx))
            }))
            .children(
                studio
                    .meta
                    .zip(studio.section)
                    .map(|(meta, section)| selection(section, meta)),
            )
            .when(studio.meta.is_some(), |d| d.child(playhead(at)))
            // Over the playhead, so a note on the current frame still shows.
            .children(studio.meta.into_iter().flat_map(|meta| {
                let top = RULER + ROW * rows as f32;
                let (bar_rows, depth) = section_rows(&studio.notes);
                let notes = studio.notes.iter().zip(bar_rows).enumerate();
                notes
                    .map(|(i, (note, row))| {
                        let bar = bar_top(row, depth);
                        tick(i, note, top, bar, depth > 1, meta, studio, cx)
                    })
                    .collect::<Vec<_>>()
            })),
    )
}

fn ruler(duration: f64, width: f32) -> impl IntoElement {
    let step = label_step(duration, width);
    // A minor mark between labels when they're more than a second apart.
    let minor = if step > 1. { step / 2. } else { step };
    let marks = (0..)
        .map(move |i| i as f64 * minor)
        .take_while(move |&t| t <= duration + 1e-9);
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(RULER))
        .border_b_1()
        .border_color(theme::LINE)
        .font_family(theme::MONO)
        .text_size(px(theme::TINY))
        .text_color(theme::FAINT)
        .children(marks.map(move |t| {
            let major = (t / step - (t / step).round()).abs() < 1e-6;
            let x = relative((t / duration) as f32);
            div()
                .absolute()
                .left(x)
                .bottom_0()
                .w(px(1.))
                .h(px(if major { 6. } else { 3. }))
                .bg(theme::LINE_STRONG)
                // Labels sit right of their mark; none past the end.
                .when(major && t < duration - 1e-9, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(4.))
                            .bottom(px(1.))
                            .whitespace_nowrap()
                            .child(label(t)),
                    )
                })
        }))
}

/// The ruler's edge, brighter where frames are drawn ahead: there the video plays at full speed.
fn ready(frames: Range<u32>, meta: Meta) -> impl IntoElement {
    let at = |frame: u32| (f64::from(frame) / meta.fps / meta.duration).min(1.) as f32;
    let (start, end) = (at(frames.start), at(frames.end));
    div()
        .absolute()
        .top(px(RULER - 2.))
        .h(px(2.))
        .left(relative(start))
        .w(relative(end - start))
        .bg(theme::FAINT)
}

/// A sequence as a quiet bar with a coloured edge and its name; pressing it seeks to its start.
fn clip(i: usize, track: &Track, meta: Meta, cx: &Context<Studio>) -> impl IntoElement {
    let start = (track.from / meta.duration).clamp(0., 1.);
    let end = ((track.from + track.duration) / meta.duration).clamp(start, 1.);
    let frame = first_frame(track.from, meta.fps);
    div()
        .id(i)
        .absolute()
        .top(px(RULER + 4. + ROW * track.depth as f32))
        .h(px(CLIP))
        .left(relative(start as f32))
        .w(relative((end - start) as f32))
        // A hair apart, so back-to-back clips read as two.
        .pr(px(2.))
        .child(
            div()
                .size_full()
                .flex()
                .items_center()
                .gap_1p5()
                .pr_1p5()
                .overflow_hidden()
                .rounded(px(theme::RADIUS_SM))
                .border_1()
                .border_color(theme::LINE)
                .bg(theme::RAISED)
                .hover(|s| s.border_color(theme::LINE_STRONG))
                .child(
                    div()
                        .w(px(2.))
                        .h_full()
                        .flex_none()
                        .bg(theme::CLIPS[i % theme::CLIPS.len()]),
                )
                .child(
                    div()
                        .text_size(px(theme::SMALL))
                        .text_color(theme::MUTED)
                        .whitespace_nowrap()
                        .child(track.name.clone()),
                ),
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.press_tracks(e.position.x, Some(frame), cx);
            }),
        )
}

/// The selected section: a band across the tracks with accent edges, tinted on the ruler.
fn selection(section: Section, meta: Meta) -> impl IntoElement {
    let at = |frame: u32| (f64::from(frame) / meta.fps / meta.duration).clamp(0., 1.) as f32;
    let (start, end) = (at(section.from), at(section.to));
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(relative(start))
        .w(relative(end - start))
        .child(
            div()
                .absolute()
                .top_0()
                .h(px(RULER))
                .left_0()
                .right_0()
                .bg(theme::alpha(theme::ACCENT, 0.12)),
        )
        .child(
            div()
                .absolute()
                .top(px(RULER))
                .bottom_0()
                .left_0()
                .right_0()
                .border_x_1()
                .border_color(theme::ACCENT)
                .bg(theme::alpha(theme::ACCENT, 0.08)),
        )
}

/// Note `i`'s tick in the lane at `top`: a mark at its time, or a bar across its section `bar` px
/// down the lane. Lit with its pin and card; pressing it pauses on the note. When sections stack
/// (`stacked`), a bar takes presses only in its own row, so the bar you see is the bar you hit.
#[allow(clippy::too_many_arguments)]
fn tick(
    i: usize,
    note: &Note,
    top: f32,
    bar: f32,
    stacked: bool,
    meta: Meta,
    studio: &Studio,
    cx: &Context<Studio>,
) -> impl IntoElement {
    let start = (note.t / meta.duration).clamp(0., 1.) as f32;
    let end = note
        .until()
        .map(|u| (u / meta.duration).clamp(0., 1.) as f32);
    let lit = studio.lit(&note.id);
    let color = theme::note(note.status == Status::Done, lit);
    let (hover_id, click_id) = (note.id.clone(), note.id.clone());
    // A stacked section's row: its bar and half the gap to the next on each side.
    let (hit_top, hit_h) = match (end, stacked) {
        (Some(_), true) => (top + bar - (BAR_STEP - BAR) / 2., BAR_STEP),
        _ => (top, NOTES),
    };
    div()
        .id(("tick", i))
        .absolute()
        .top(px(hit_top))
        .h(px(hit_h))
        .left(relative(start))
        .flex()
        .items_center()
        .cursor_pointer()
        .map(|d| match end {
            // A section: a bar from its start to its end, in its row.
            Some(end) => d.w(relative(end - start)).min_w(px(2.)).child(
                div()
                    .absolute()
                    .top(px(bar - (hit_top - top)))
                    .w_full()
                    .h(px(BAR))
                    .rounded_full()
                    .bg(color),
            ),
            // A wider target than the mark, centred on it.
            None => d.w(px(9.)).ml(px(-4.)).justify_center().child(
                div()
                    .w(px(2.))
                    .h(px(if lit { 12. } else { 10. }))
                    .rounded_full()
                    .bg(color),
            ),
        })
        .on_hover(
            cx.listener(move |this, hovered: &bool, _, cx| {
                this.hover_note(&hover_id, *hovered, cx)
            }),
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.press_note(&click_id, e.position.x, cx);
            }),
        )
}

/// Each note's row among overlapping section bars (0 for a single-frame note), and how many rows
/// there are: a section goes in the first row free by its start. `notes` are in time order.
pub fn section_rows(notes: &[Note]) -> (Vec<usize>, usize) {
    let mut ends: Vec<f64> = Vec::new();
    let rows = notes
        .iter()
        .map(|note| {
            let Some(until) = note.until() else { return 0 };
            let row = match ends.iter().position(|&end| end <= note.t) {
                Some(row) => row,
                None => {
                    ends.push(until);
                    ends.len() - 1
                }
            };
            ends[row] = until;
            row
        })
        .collect();
    (rows, ends.len())
}

/// How far down the lane a section bar in `row` of `depth` rows sits: the rows centred together.
fn bar_top(row: usize, depth: usize) -> f32 {
    let depth = depth.clamp(1, BAR_ROWS);
    let stack = BAR + BAR_STEP * (depth - 1) as f32;
    (NOTES - stack) / 2. + BAR_STEP * row.min(BAR_ROWS - 1) as f32
}

/// A white line through the ruler, clips and notes lane, with a small head on the ruler.
fn playhead(at: f32) -> impl IntoElement {
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(relative(at))
        .child(
            div()
                .absolute()
                .top(px(RULER - 9.))
                .left(px(-4.))
                .size(px(9.))
                .rounded(px(2.))
                .bg(theme::TEXT),
        )
        .child(
            div()
                .absolute()
                .top(px(RULER - 2.))
                .bottom_0()
                .w(px(1.))
                .bg(theme::TEXT),
        )
}

/// Seconds between ruler labels: the smallest of 1, 2, 5, 10, 15, 30 s and whole minutes that
/// keeps labels `LABEL_ROOM` apart on a timeline `width` px wide.
pub fn label_step(duration: f64, width: f32) -> f64 {
    let per_second = f64::from(width) / duration.max(1e-9);
    [1., 2., 5., 10., 15., 30., 60., 120., 300., 600.]
        .into_iter()
        .find(|step| step * per_second >= f64::from(LABEL_ROOM))
        .unwrap_or(600.)
}

/// `5s` under a minute, `1:05` from one.
fn label(t: f64) -> String {
    let s = t.round() as u64;
    match s {
        0..60 => format!("{s}s"),
        _ => format!("{}:{:02}", s / 60, s % 60),
    }
}
