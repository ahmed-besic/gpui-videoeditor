//! The header: project / scene, the video's format, and a status on the right.

use gpui::{FontWeight, Rgba, div, prelude::*, px};

use super::{Status, Studio, theme};

pub fn render(studio: &Studio) -> impl IntoElement {
    let format = studio.meta.map(|m| {
        format!(
            "{}×{} · {} fps · {:.2} s",
            m.width, m.height, m.fps, m.duration
        )
    });
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .h(px(theme::BAR))
        .px(px(theme::GUTTER))
        .border_b_1()
        .border_color(theme::LINE)
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .when(!studio.project.is_empty(), |d| {
                    d.child(div().text_color(theme::MUTED).child(studio.project.clone()))
                        .child(div().text_color(theme::FAINT).child("/"))
                })
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(studio.name.clone()),
                ),
        )
        .children(format.map(|f| {
            div()
                .font_family(theme::MONO)
                .text_size(px(theme::SMALL))
                .text_color(theme::FAINT)
                .child(f)
        }))
        .child(div().flex_1())
        .child(status(studio.status()))
}

fn status(status: Status) -> impl IntoElement {
    let numbers = matches!(status, Status::Playing { .. });
    let (mark, label, color) = match status {
        Status::Loading => (theme::FAINT, "Loading…".to_owned(), theme::FAINT),
        Status::Failed => (theme::ERROR, "Error".to_owned(), theme::TEXT),
        Status::Before => (theme::MUTED, "Before the reload".to_owned(), theme::TEXT),
        Status::Reloaded => (theme::ACCENT, "Reloaded".to_owned(), theme::TEXT),
        Status::Playing { shown, fps } => (
            theme::FAINT,
            format!("{shown} / {} fps", fps.round()),
            theme::MUTED,
        ),
        Status::Watching => (theme::FAINT, "Watching".to_owned(), theme::FAINT),
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_size(px(theme::SMALL))
        .text_color(color)
        .when(numbers, |d| d.font_family(theme::MONO))
        .child(dot(mark))
        .child(label)
}

fn dot(color: Rgba) -> impl IntoElement {
    div().size(px(6.)).rounded_full().bg(color)
}
