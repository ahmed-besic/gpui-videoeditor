//! The video: the frame letterboxed on black with a hairline edge, and the error overlay.

use gpui::{
    BorderStyle, Bounds, Corners, Pixels, Size, canvas, div, outline, point, prelude::*, px,
    relative, size,
};

use super::{Studio, theme};

pub fn render(studio: &Studio) -> impl IntoElement {
    let area = studio.canvas_bounds.clone();
    let video = studio.meta.map(|m| size(m.width as f32, m.height as f32));
    let image = studio.shown.as_ref().map(|f| f.image.clone());
    let last_good = studio.shown.is_some();
    div()
        .flex_1()
        .min_h_0()
        .relative()
        .p(px(theme::GUTTER))
        .child(
            canvas(
                move |bounds, _, _| area.set(bounds),
                move |bounds, _, window, _| {
                    let Some(video) = video else { return };
                    let at = fit(video, bounds);
                    window.paint_quad(outline(at.dilate(px(1.)), theme::LINE, BorderStyle::Solid));
                    if let Some(image) = image {
                        // Fails only for an empty image, which there's nothing to show of.
                        let _ = window.paint_image(at, at, Corners::default(), image, 0, false);
                    }
                },
            )
            .size_full(),
        )
        .when(studio.shown.is_none() && studio.error.is_none(), |d| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme::FAINT)
                    .child("Loading…"),
            )
        })
        .children(studio.error.clone().map(|message| {
            // Over the bottom of the video; the last good frame stays visible above it.
            div()
                .absolute()
                .left(px(theme::GUTTER * 2.))
                .right(px(theme::GUTTER * 2.))
                .bottom(px(theme::GUTTER * 2.))
                .max_h(relative(0.7))
                .flex()
                .overflow_hidden()
                .rounded_md()
                .border_1()
                .border_color(theme::LINE_STRONG)
                .bg(theme::alpha(theme::PANEL, 0.96))
                .child(div().w(px(2.)).flex_none().bg(theme::ERROR))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .min_w_0()
                        .px_4()
                        .py_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().text_color(theme::ERROR).child("Error"))
                                .when(last_good, |d| {
                                    d.child(
                                        div()
                                            .text_color(theme::FAINT)
                                            .child("showing the last good frame"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .font_family(theme::MONO)
                                .text_size(px(theme::SMALL))
                                .text_color(theme::MUTED)
                                .child(message),
                        ),
                )
        }))
}

/// Where a `video`-sized frame sits in `area`: as large as fits, centred, on whole pixels so its
/// edge stays a crisp hairline.
pub fn fit(video: Size<f32>, area: Bounds<Pixels>) -> Bounds<Pixels> {
    let (w, h) = (f32::from(area.size.width), f32::from(area.size.height));
    let scale = (w / video.width).min(h / video.height);
    let (fw, fh) = (
        (video.width * scale).round(),
        (video.height * scale).round(),
    );
    let x = (f32::from(area.origin.x) + (w - fw) / 2.).round();
    let y = (f32::from(area.origin.y) + (h - fh) / 2.).round();
    Bounds::new(point(px(x), px(y)), size(px(fw), px(fh)))
}
