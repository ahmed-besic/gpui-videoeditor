//! The timeline: a ruler in seconds, sequences as clips, a lane kept for note marks, and the
//! playhead. Press anywhere but on a clip to scrub; press a clip to jump to its start.

use gpui::{Context, MouseButton, MouseDownEvent, canvas, div, prelude::*, px, relative};

use super::{Studio, first_frame, theme, worker::Track};
use crate::js::Meta;

const RULER: f32 = 22.;
const ROW: f32 = 24.;
const CLIP: f32 = 20.;
/// Room under the clips for note marks (#44).
const NOTES: f32 = 14.;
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
                cx.listener(|this, e: &MouseDownEvent, _, cx| this.start_scrub(e.position.x, cx)),
            )
            .child(
                canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .children(studio.meta.map(|meta| ruler(meta.duration, width)))
            .children(studio.meta.into_iter().flat_map(move |meta| {
                tracks
                    .iter()
                    .enumerate()
                    .map(move |(i, track)| clip(i, track, meta, cx))
            }))
            .when(studio.meta.is_some(), |d| d.child(playhead(at))),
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
                .rounded(px(4.))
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
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.seek(frame);
                cx.notify();
            }),
        )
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
