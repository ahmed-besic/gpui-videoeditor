//! The notes panel: every note by time, each a card that seeks to it. Answered ones show the
//! agent's reply with Accept and Reopen. `N` hides it and the video takes the room.

use gpui::{Context, FontWeight, Rgba, SharedString, div, prelude::*, px, svg};

use super::{
    Studio,
    canvas::CHECK,
    theme,
    transport::{clock, span},
};
use crate::notes::{self, Note, Status};

const WIDTH: f32 = 300.;
/// A card's number badge.
const BADGE: f32 = 20.;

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
                .when(open > 0, |d| d.child(count(open, "open", theme::MUTED)))
                .when(answered > 0, |d| {
                    d.child(count(answered, "answered", theme::ACCENT))
                })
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
fn count(n: usize, what: &'static str, color: Rgba) -> impl IntoElement {
    div()
        .flex()
        .gap_1()
        .text_size(px(theme::SMALL))
        .text_color(theme::FAINT)
        .child(
            div()
                .font_family(theme::MONO)
                .text_color(color)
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
        .rounded(px(4.))
        .border_1()
        .border_color(theme::LINE_STRONG)
        .font_family(theme::MONO)
        .text_size(px(theme::TINY))
        .text_color(theme::FAINT)
        .child(key)
}

/// Note `i`: its number, time and element, the note, and for an answered one the reply with
/// Accept and Reopen. Pressing it pauses on the note's frame.
fn card(i: usize, note: &Note, studio: &Studio, cx: &Context<Studio>) -> impl IntoElement {
    let done = note.status == Status::Done;
    let lit = studio.lit(&note.id);
    let (hover_id, click_id) = (note.id.clone(), note.id.clone());
    let time = match note.until() {
        Some(until) => span(note.t, until),
        None => clock(note.t).to_string(),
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
        .when(lit, |d| d.bg(theme::PANEL))
        .hover(|s| s.bg(theme::PANEL))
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
        .child(badge(i, note, lit))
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
                            d.child(
                                div()
                                    .flex_none()
                                    .w(px(10.))
                                    .h(px(3.))
                                    .rounded_full()
                                    .bg(if lit { theme::ACCENT } else { theme::FAINT }),
                            )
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
                                    .text_color(theme::ACCENT),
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

/// The card's number, styled like its pin: light while open, dark once answered.
fn badge(i: usize, note: &Note, lit: bool) -> impl IntoElement {
    let done = note.status == Status::Done;
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(BADGE))
        .rounded_full()
        .border_1()
        .font_family(theme::MONO)
        .text_size(px(theme::TINY))
        .font_weight(FontWeight::SEMIBOLD)
        .map(|d| match done {
            true => d
                .border_color(theme::LINE_STRONG)
                .bg(theme::RAISED)
                .text_color(theme::MUTED),
            false => d
                .border_color(theme::TEXT)
                .bg(theme::TEXT)
                .text_color(theme::BG),
        })
        .map(|d| match (lit, note.tag()) {
            (true, _) => d.border_color(theme::ACCENT),
            (false, Some(tag)) => d.border_color(theme::tag(tag)),
            (false, None) => d,
        })
        .child((i + 1).to_string())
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
        .h(px(24.))
        .px_2p5()
        .rounded(px(5.))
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
