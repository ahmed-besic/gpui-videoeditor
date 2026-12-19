//! The notes panel: every note by time, each a card that seeks to it. Answered ones show the
//! agent's reply with Accept and Reopen. `N` hides it and the video takes the room.

use gpui::{Context, FontWeight, SharedString, div, prelude::*, px, svg};

use super::{
    Studio, theme,
    transport::{seconds, span},
};
use crate::notes::{self, Note, Status};

const CHECK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 8.5l3 3 6-7"/></svg>"##;

const WIDTH: f32 = 300.;
/// A note's number disc, on its card and as its pin.
pub const BADGE: f32 = 22.;

pub fn render(studio: &Studio, cx: &Context<Studio>) -> impl IntoElement {
    let answered = studio
        .notes
        .iter()
        .filter(|n| n.status == Status::Done)
        .count();
    let open = studio.notes.len() - answered;
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(WIDTH))
        .border_l_1()
        .border_color(theme::LINE)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .h(px(theme::BAR))
                .px(px(theme::GUTTER))
                .border_b_1()
                .border_color(theme::LINE)
                .child(div().font_weight(FontWeight::MEDIUM).child("Notes"))
                .when(open > 0, |d| d.child(count(open, "open")))
                .when(answered > 0, |d| d.child(count(answered, "answered")))
                .child(div().flex_1())
                .child(key("N")),
        )
        .children(studio.notes_error.clone().map(|message| {
            div()
                .flex()
                .flex_none()
                .gap_2()
                .px(px(theme::GUTTER))
                .py_2()
                .border_b_1()
                .border_color(theme::LINE)
                .text_size(px(theme::SMALL))
                .child(div().w(px(2.)).flex_none().bg(theme::ERROR))
                .child(
                    div()
                        .min_w_0()
                        .font_family(theme::MONO)
                        .text_color(theme::MUTED)
                        .child(message),
                )
        }))
        .map(|d| match studio.notes.is_empty() {
            true => d.child(empty(studio)),
            false => d.child(
                div()
                    .id("notes")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&studio.panel_scroll)
                    .children(
                        studio
                            .notes
                            .iter()
                            .enumerate()
                            .map(|(i, note)| card(i, note, studio, cx)),
                    ),
            ),
        })
}

/// `3 open`, the number in mono.
fn count(n: usize, what: &'static str) -> impl IntoElement {
    div()
        .flex()
        .gap_1()
        .text_size(px(theme::SMALL))
        .text_color(theme::FAINT)
        .child(
            div()
                .font_family(theme::MONO)
                .text_color(theme::MUTED)
                .child(n.to_string()),
        )
        .child(what)
}

pub fn key(key: &'static str) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(18.))
        .h(px(18.))
        .px_1()
        .rounded(px(theme::RADIUS_SM))
        .border_1()
        .border_color(theme::LINE_STRONG)
        .font_family(theme::MONO)
        .text_size(px(theme::TINY))
        .text_color(theme::FAINT)
        .child(key)
}

/// Note `i`: its number (✓ once answered), time and element, the note, and for an answered one
/// the reply with Accept and Reopen. Pressing it pauses on the note's frame.
fn card(i: usize, note: &Note, studio: &Studio, cx: &Context<Studio>) -> impl IntoElement {
    let done = note.status == Status::Done;
    let lit = studio.lit(&note.id);
    let (hover_id, click_id) = (note.id.clone(), note.id.clone());
    let time = match note.until() {
        Some(until) => span(note.t, until),
        None => seconds(note.t),
    };
    div()
        .id(("note", i))
        .relative()
        .flex()
        .flex_none()
        .gap_3()
        .px(px(theme::GUTTER))
        .py_3()
        .border_b_1()
        .border_color(theme::LINE)
        .cursor_pointer()
        // Hovering lights the note, so hovered and selected look the same.
        .when(lit, |d| d.bg(theme::PANEL))
        .on_hover(
            cx.listener(move |this, hovered: &bool, _, cx| {
                this.hover_note(&hover_id, *hovered, cx)
            }),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.go_to_note(&click_id, cx)))
        // The lit card's edge, in the accent its pin and tick share.
        .when(lit, |d| {
            d.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.))
                    .bg(theme::ACCENT),
            )
        })
        .child(badge(i, note, lit).size(px(BADGE)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .h(px(BADGE))
                        .font_family(theme::MONO)
                        .text_size(px(theme::SMALL))
                        .text_color(theme::MUTED)
                        // A section's bar, as on the timeline and under its pin.
                        .when(note.until().is_some(), |d| {
                            d.child(section_mark().bg(theme::note(done, lit)))
                        })
                        .child(div().flex_none().child(time))
                        .children(subject(note.element.as_deref(), note.text.as_deref()).map(
                            |subject| {
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(theme::SANS)
                                    .text_color(theme::FAINT)
                                    .child(subject)
                            },
                        )),
                )
                .child(div().text_color(theme::TEXT).child(note.note.clone()))
                .when(done, |d| {
                    d.children(note.reply.clone().map(|reply| {
                        div()
                            .flex()
                            .gap_2()
                            .mt_1()
                            .text_color(theme::MUTED)
                            .child(
                                svg()
                                    .data(CHECK)
                                    .flex_none()
                                    .mt(px(3.))
                                    .size(px(12.))
                                    .text_color(theme::MUTED),
                            )
                            .child(div().min_w_0().child(reply))
                    }))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .mt_2()
                            .child(action(("accept", i), "Accept", true).on_click(cx.listener({
                                let id = note.id.clone();
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.answer(&id, true, cx)
                                }
                            })))
                            .child(
                                action(("reopen", i), "Reopen", false).on_click(cx.listener({
                                    let id = note.id.clone();
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.answer(&id, false, cx)
                                    }
                                })),
                            ),
                    )
                }),
        )
}

/// What a note is on: the element's text, or the end of its path (`div[1] > text[0]`).
pub fn subject(element: Option<&str>, text: Option<&str>) -> Option<String> {
    if let Some(text) = text {
        return Some(format!("“{text}”"));
    }
    let path = element?;
    let tail = path.rsplitn(3, " > ").collect::<Vec<_>>();
    Some(tail.into_iter().rev().collect::<Vec<_>>().join(" > "))
}

/// Note `i`'s number disc, the same as its card's badge and as its pin: light while open, dark
/// with a ✓ once answered, ringed in the accent while lit (else in its tag's colour). Sized by
/// the caller.
pub fn badge(i: usize, note: &Note, lit: bool) -> gpui::Div {
    let done = note.status == Status::Done;
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_2()
        .border_color(match (lit, note.tag()) {
            (true, _) => theme::ACCENT,
            (false, Some(tag)) => theme::tag(tag),
            (false, None) if done => theme::LINE_STRONG,
            (false, None) => theme::alpha(theme::BG, 0.7),
        })
        .font_family(theme::MONO)
        .text_size(px(theme::TINY))
        .font_weight(FontWeight::SEMIBOLD)
        .map(|d| match done {
            true => d
                .bg(theme::alpha(theme::PANEL, 0.9))
                .child(svg().data(CHECK).size(px(10.)).text_color(theme::TEXT)),
            false => d
                .bg(theme::TEXT)
                .text_color(theme::BG)
                .child((i + 1).to_string()),
        })
}

/// A section note's short bar, the same under its pin, on its card and in the composer; the
/// caller colours it.
pub fn section_mark() -> gpui::Div {
    div().flex_none().w(px(12.)).h(px(3.)).rounded_full()
}

fn action(
    id: (&'static str, usize),
    label: &'static str,
    primary: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(theme::CONTROL))
        .px_2p5()
        .rounded(px(theme::RADIUS_SM))
        .cursor_pointer()
        .text_size(px(theme::SMALL))
        .font_weight(FontWeight::MEDIUM)
        .map(|d| match primary {
            true => d
                .bg(theme::TEXT)
                .text_color(theme::BG)
                .hover(|s| s.bg(theme::MUTED)),
            false => d
                .border_1()
                .border_color(theme::LINE_STRONG)
                .text_color(theme::MUTED)
                .hover(|s| s.text_color(theme::TEXT).bg(theme::RAISED)),
        })
        .child(label)
}

/// What the panel says before there are notes: where they come from.
fn empty(studio: &Studio) -> impl IntoElement {
    let file: SharedString = notes::path(&studio.scene)
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default()
        .into();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .gap_2()
        .px(px(theme::GUTTER))
        .pt(px(theme::GUTTER * 2.))
        .child(div().font_weight(FontWeight::MEDIUM).child("No notes yet"))
        .child(
            div()
                .text_size(px(theme::SMALL))
                .text_color(theme::MUTED)
                .child(
                    "Pause, then click the video where something should change, and type a \
                     note. Notes are kept in",
                ),
        )
        .child(
            div()
                .font_family(theme::MONO)
                .text_size(px(theme::SMALL))
                .text_color(theme::TEXT)
                .child(file),
        )
        .child(
            div()
                .text_size(px(theme::SMALL))
                .text_color(theme::MUTED)
                .child(
                    "Your agent reads them with gve check and answers each; accept or reopen \
                     the answer here.",
                ),
        )
}
