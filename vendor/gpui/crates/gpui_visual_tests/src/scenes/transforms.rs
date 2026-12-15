//! Scenes of elements transformed when painted.

use gpui::{
    AnyElement, BoxShadow, ImageSource, IntoElement, ParentElement as _, PathBuilder, Styled as _,
    div, img, point, px, radians, relative, size, svg,
};

use crate::{
    cells::{label, painted, scene_root},
    scene::{Palette, SceneSpec, element_view},
    scenes::images,
};

/// A card with every kind of primitive an element paints: a shadow, a rounded background and
/// border, text with an underline, an image, an SVG and a path.
fn card(palette: &Palette) -> AnyElement {
    let accent = palette.accent;
    div()
        .flex_none()
        .w(px(150.))
        .h(px(110.))
        .p_2()
        .flex()
        .flex_col()
        .gap_1()
        .rounded(px(14.))
        .border_2()
        .border_color(accent)
        .bg(palette.raised)
        .shadow(vec![
            BoxShadow::new(px(0.), px(6.), palette.shadow).blur_radius(px(10.)),
        ])
        .font_family("IBM Plex Sans")
        .text_size(px(14.))
        .text_color(palette.text)
        .child(
            div()
                .flex()
                .gap_1()
                .child("Card")
                .child(div().underline().child("title")),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .items_center()
                .child(
                    img(ImageSource::Render(images::hue_field()))
                        .flex_none()
                        .size(px(40.))
                        .rounded(px(8.)),
                )
                .child(
                    svg()
                        .data(images::POINTER_SVG)
                        .flex_none()
                        .size(px(24.))
                        .text_color(accent),
                )
                .child(
                    div()
                        .flex_none()
                        .size(px(40.))
                        .child(painted(move |bounds, window, _| {
                            let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
                            let mut builder = PathBuilder::fill();
                            builder.move_to(at(20., 2.));
                            builder.line_to(at(38., 38.));
                            builder.curve_to(at(2., 38.), at(20., 26.));
                            builder.close();
                            if let Ok(path) = builder.build() {
                                window.paint_path(path, accent);
                            }
                        })),
                ),
        )
        .into_any_element()
}

/// A column of the transforms scene: a label above a box the same size for every column.
fn column(palette: &Palette, title: &'static str, content: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(label(palette, title))
        .child(
            div()
                .w(px(250.))
                .h(px(250.))
                .flex()
                .items_center()
                .justify_center()
                .child(content),
        )
        .into_any_element()
}

pub(crate) fn transforms() -> SceneSpec {
    SceneSpec::new(
        "transforms",
        "The same card, untransformed; rotated 12° clockwise and scaled 1.3 about its center; \
         and, also rotated and scaled, inside a box rotated 20° counterclockwise, so 8° \
         counterclockwise in all, which paints its border over the card where they overlap. \
         Each card has a blurred drop shadow below it, a 2 px border \
         with rounded corners, underlined text, a rounded image, an arrow pointing along the \
         card's top edge and a filled curved triangle. Everything in a card must turn and \
         grow with it, keeping its edges and corners antialiased and its border even.",
        size(px(820.), px(360.)),
        |palette, _, cx| {
            let palette = *palette;
            element_view(cx, move |_, _| {
                let rotated = || card(&palette);
                scene_root(&palette, "transforms").child(
                    div()
                        .flex()
                        .gap_4()
                        .child(column(&palette, "none", card(&palette)))
                        .child(column(
                            &palette,
                            "rotate 12°, scale 1.3",
                            div()
                                .rotate(radians(12f32.to_radians()))
                                .scale(1.3)
                                .child(rotated()),
                        ))
                        .child(column(
                            &palette,
                            "inside a box rotated -20°",
                            div()
                                .p(px(36.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(palette.muted_text)
                                .bg(palette.surface)
                                .rotate(radians(-20f32.to_radians()))
                                .transform_origin(relative(0.5), relative(0.5))
                                .child(
                                    div()
                                        .rotate(radians(12f32.to_radians()))
                                        .scale(1.3)
                                        .child(rotated()),
                                ),
                        )),
                )
            })
        },
    )
}

pub(crate) fn transform_axes() -> SceneSpec {
    SceneSpec::new(
        "transform_axes",
        "Squares with a 4 px corner radius and a border, transformed about their top left \
         corner, the left square's position, so all of them start there: untransformed; moved \
         right by half their size; scaled 1.5 across and 0.5 down; and rotated 45° clockwise, \
         hanging from its top corner.",
        size(px(520.), px(160.)),
        |palette, _, cx| {
            let palette = *palette;
            element_view(cx, move |_, _| {
                let square = || {
                    div()
                        .flex_none()
                        .size(px(60.))
                        .rounded(px(4.))
                        .border_2()
                        .border_color(palette.accent)
                        .bg(palette.surface)
                        .transform_origin(relative(0.), relative(0.))
                };
                let at = |content| div().w(px(110.)).h(px(80.)).child(content);
                scene_root(&palette, "transform_axes").child(
                    div()
                        .flex()
                        .gap_2()
                        .child(at(square()))
                        .child(at(square().translate(relative(0.5), px(0.))))
                        .child(at(square().scale_x(1.5).scale_y(0.5)))
                        .child(at(square().rotate(radians(45f32.to_radians())))),
                )
            })
        },
    )
}
