//! The transport: the frame number, one control group (step, play/pause, step, time, loop)
//! centred under the video, and a quiet `?` that lists the keys. With a section selected, the
//! loop control says its times: that's what L loops.

use gpui::{Context, Rgba, SharedString, div, prelude::*, px, svg};

use super::{PlayPause, Studio, last_frame, theme};

const PLAY: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M4.5 2.9v10.2a.7.7 0 0 0 1.07.6l8.1-5.1a.7.7 0 0 0 0-1.2l-8.1-5.1a.7.7 0 0 0-1.07.6z"/></svg>"#;
const PAUSE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect x="3.5" y="2.5" width="3" height="11" rx=".8"/><rect x="9.5" y="2.5" width="3" height="11" rx=".8"/></svg>"#;
const STEP_BACK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect x="3" y="3" width="1.8" height="10" rx=".6"/><path d="M12.5 3.7v8.6a.7.7 0 0 1-1.1.57L5.5 8.57a.7.7 0 0 1 0-1.14l5.9-4.3a.7.7 0 0 1 1.1.57z"/></svg>"#;
const STEP_FORWARD: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect x="11.2" y="3" width="1.8" height="10" rx=".6"/><path d="M3.5 3.7v8.6a.7.7 0 0 0 1.1.57l5.9-4.3a.7.7 0 0 0 0-1.14L4.6 3.13a.7.7 0 0 0-1.1.57z"/></svg>"#;
const LOOP: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M11 1.75l2 2-2 2"/><path d="M3 7.25v-.5a3 3 0 0 1 3-3h7"/><path d="M5 14.25l-2-2 2-2"/><path d="M13 8.75v.5a3 3 0 0 1-3 3H3"/></svg>"##;

pub fn render(studio: &Studio, cx: &mut Context<Studio>) -> impl IntoElement {
    let playing = studio.playing();
    let (time, duration, frame) = match studio.meta {
        Some(meta) => (
            clock(f64::from(studio.frame) / meta.fps),
            clock(meta.duration),
            format!("frame {} / {}", studio.frame, last_frame(meta)),
        ),
        None => (clock(0.), clock(0.), String::new()),
    };
    let section = studio
        .meta
        .zip(studio.section)
        .map(|(meta, s)| span(f64::from(s.from) / meta.fps, f64::from(s.to) / meta.fps));
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .h(px(theme::BAR))
        .px(px(theme::GUTTER))
        .border_t_1()
        .border_color(theme::LINE)
        // Equal sides, so the group sits in the middle.
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(theme::MONO)
                .text_size(px(theme::SMALL))
                .text_color(theme::FAINT)
                .child(frame),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(32.))
                .px(px(3.))
                .gap(px(2.))
                .rounded(px(theme::RADIUS))
                .border_1()
                .border_color(theme::LINE)
                .bg(theme::PANEL)
                .child(
                    button("back", STEP_BACK, theme::MUTED)
                        .on_click(cx.listener(|this, _, _, cx| this.step(-1, cx))),
                )
                .child(
                    button("play", if playing { PAUSE } else { PLAY }, theme::BG)
                        .bg(theme::TEXT)
                        .hover(|s| s.bg(theme::MUTED))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.play_pause(&PlayPause, window, cx)
                        })),
                )
                .child(
                    button("forward", STEP_FORWARD, theme::MUTED)
                        .on_click(cx.listener(|this, _, _, cx| this.step(1, cx))),
                )
                .child(divider())
                .child(
                    div()
                        .flex()
                        .gap_1p5()
                        .px_1p5()
                        .font_family(theme::MONO)
                        .text_size(px(theme::SMALL))
                        .child(time)
                        .child(
                            div()
                                .text_color(theme::FAINT)
                                .child(format!("/ {duration}")),
                        ),
                )
                .child(divider())
                .child(
                    button(
                        "loop",
                        LOOP,
                        if studio.looping {
                            theme::ACCENT
                        } else {
                            theme::MUTED
                        },
                    )
                    .when(studio.looping, |b| b.bg(theme::alpha(theme::ACCENT, 0.15)))
                    .when_some(section, |b, times| {
                        b.w_auto()
                            .gap_1p5()
                            .px_2()
                            .font_family(theme::MONO)
                            .text_size(px(theme::SMALL))
                            .text_color(match studio.looping {
                                true => theme::ACCENT,
                                false => theme::MUTED,
                            })
                            .child(times)
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_loop(cx))),
                ),
        )
        .child(div().flex().flex_1().min_w_0().justify_end().child(keys()))
}

/// A note's time, `8.00s`, as `check` and the ruler say it; the playhead has the `clock`.
pub fn seconds(t: f64) -> String {
    format!("{t:.2}s")
}

/// A section's times, `3.00–5.47s`, wherever one is shown.
pub fn span(from: f64, to: f64) -> String {
    format!("{from:.2}–{to:.2}s")
}

/// `mm:ss.cc`.
pub fn clock(seconds: f64) -> SharedString {
    let cs = (seconds.max(0.) * 100.).round() as u64;
    format!("{:02}:{:02}.{:02}", cs / 6000, cs / 100 % 60, cs % 100).into()
}

fn button(id: &'static str, icon: &'static [u8], color: Rgba) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(26.))
        .rounded(px(theme::RADIUS_SM))
        .cursor_pointer()
        .hover(|s| s.bg(theme::RAISED))
        .child(svg().data(icon).size(px(14.)).text_color(color))
}

fn divider() -> impl IntoElement {
    div().w(px(1.)).h(px(16.)).mx_1().bg(theme::LINE_STRONG)
}

/// A `?` that, hovered, shows the keys above it.
fn keys() -> impl IntoElement {
    div()
        .id("keys")
        .group("keys")
        .relative()
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(20.))
                .rounded_full()
                .border_1()
                .border_color(theme::LINE_STRONG)
                .text_size(px(theme::TINY))
                .text_color(theme::FAINT)
                .group_hover("keys", |s| {
                    s.text_color(theme::TEXT).border_color(theme::FAINT)
                })
                .child("?"),
        )
        .child(
            div()
                .invisible()
                .group_hover("keys", |s| s.visible())
                .absolute()
                .bottom(px(28.))
                .right_0()
                .w(px(250.))
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded(px(theme::RADIUS))
                .border_1()
                .border_color(theme::LINE_STRONG)
                .bg(theme::PANEL)
                .shadow_md()
                .text_size(px(theme::SMALL))
                .text_color(theme::MUTED)
                .child(hint("Space", "Play / pause"))
                .child(hint("← →", "Step a frame"))
                .child(hint("Home End", "Start / end"))
                .child(hint("Drag clips", "Select a section"))
                .child(hint("L", "Loop (the section)"))
                .child(hint("Esc", "Clear the section"))
                .child(hint("N", "Notes panel"))
                .child(hint("Click", "Note on the paused video"))
                .child(hint("Hold B", "Before a reload")),
        )
}

fn hint(key: &'static str, what: &'static str) -> impl IntoElement {
    div().flex().justify_between().child(what).child(
        div()
            .font_family(theme::MONO)
            .text_color(theme::FAINT)
            .child(key),
    )
}
