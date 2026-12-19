//! The video: the frame letterboxed on black with a hairline edge, the notes pinned on this
//! frame, the composer of a new one, what the last reload changed, and the error overlay.

use gpui::{
    AnyElement, BorderStyle, Bounds, Context, Corners, CursorStyle, MouseButton, MouseDownEvent,
    Pixels, Point, Size, canvas, div, outline, point, prelude::*, px, quad, size,
};

use super::{
    Studio, composer,
    panel::{BADGE as PIN, badge, section_mark},
    theme,
};
use crate::notes::{Note, Status};

/// How far an element's outline (lit, or changed by a reload) sits outside its box.
const OUTLINE: f32 = 3.;

pub fn render(studio: &Studio, cx: &Context<Studio>) -> impl IntoElement {
    let area = studio.canvas_bounds.clone();
    let laid = area.get();
    let view = cx.entity_id();
    let video = studio.meta.map(|m| size(m.width as f32, m.height as f32));
    let before = studio.before().is_some();
    let image = match studio.before() {
        Some(before) => Some(before.image.clone()),
        None => studio.shown.as_ref().map(|f| f.image.clone()),
    };
    let flashed = studio
        .flash()
        .map(|(strength, changed)| (strength, changed.to_vec()));
    div()
        .flex_1()
        .min_h_0()
        .relative()
        .p(px(theme::GUTTER))
        .child(
            div()
                .size_full()
                .relative()
                .child(
                    canvas(
                        move |bounds, window, _| {
                            // Pins are placed from the last layout: place them again when it moves.
                            if area.replace(bounds) != bounds {
                                window.on_next_frame(move |_, cx| cx.notify(view));
                            }
                        },
                        move |bounds, _, window, _| {
                            let Some(video) = video else { return };
                            let at = fit(video, bounds);
                            window.paint_quad(outline(
                                at.dilate(px(1.)),
                                theme::LINE,
                                BorderStyle::Solid,
                            ));
                            if let Some(image) = image {
                                // Fails only for an empty image, which there's nothing to show of.
                                let _ =
                                    window.paint_image(at, at, Corners::default(), image, 0, false);
                            }
                            if let Some((strength, changed)) = flashed {
                                paint_changed(&changed, strength, video, at, window);
                            }
                        },
                    )
                    .size_full(),
                )
                .when_some(video, |d, video| {
                    // Paused, a click notes what's under it.
                    d.when(!studio.playing(), |d| d.cursor(CursorStyle::Crosshair))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                                let at = fit(video, this.canvas_bounds.get());
                                let scale = video.width / f32::from(at.size.width);
                                let p = (e.position - at.origin).map(|d| d * scale);
                                let inside = (0. ..=video.width).contains(&f32::from(p.x))
                                    && (0. ..=video.height).contains(&f32::from(p.y));
                                if inside {
                                    // Studio's root would take focus back from the note field.
                                    window.prevent_default();
                                    this.press_video(p, window, cx);
                                }
                            }),
                        )
                        .children(marks(studio, video, laid, cx))
                })
                .when_some(video.filter(|_| before), |d, video| {
                    d.child(before_label(fit(video, laid).origin - laid.origin))
                })
                .children(studio.error.clone().map(|message| {
                    // Inside the video's bottom edge (the area's, before there's a video); the
                    // last good frame stays visible above it.
                    let at = video.map_or(laid, |video| fit(video, laid));
                    error(message, at, laid, studio.shown.is_some())
                })),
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
}

/// The error over the bottom of the frame at `at` (in the canvas area `area`), saying whether the
/// last good frame shows above it.
fn error(
    message: gpui::SharedString,
    at: Bounds<Pixels>,
    area: Bounds<Pixels>,
    last_good: bool,
) -> impl IntoElement {
    let inset = px(theme::GUTTER);
    div()
        .absolute()
        .left(at.left() - area.left() + inset)
        .right(area.right() - at.right() + inset)
        .bottom(area.bottom() - at.bottom() + inset)
        // At most 70% of the video, so the last good frame it talks about stays in view.
        .max_h((at.size.height * 0.7 - inset).max(px(0.)))
        .flex()
        .overflow_hidden()
        .rounded(px(theme::RADIUS))
        .border_1()
        .border_color(theme::LINE_STRONG)
        .bg(theme::alpha(theme::PANEL, 0.96))
        .shadow_md()
        .child(div().w(px(2.)).flex_none().bg(theme::ERROR))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .min_w_0()
                .p_3()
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
}

/// The pins of the notes on this frame, and the element of a lit one outlined, placed on the
/// frame letterboxed in `area` (positions relative to `area`).
fn marks(
    studio: &Studio,
    video: Size<f32>,
    area: Bounds<Pixels>,
    cx: &Context<Studio>,
) -> Vec<AnyElement> {
    let at = fit(video, area);
    let scale = f32::from(at.size.width) / video.width;
    let place = |x: f32, y: f32| at.origin - area.origin + point(px(x * scale), px(y * scale));
    let targets = studio.shown.as_ref().map_or(&[][..], |f| &f.targets[..]);
    let here = || {
        studio
            .notes
            .iter()
            .enumerate()
            .filter(|(_, n)| studio.on_frame(n))
    };
    let outlines = here()
        .filter(|(_, n)| studio.lit(&n.id))
        .filter_map(|(_, n)| {
            let path = n.element.as_deref()?;
            targets.iter().find(|t| t.path == path)
        })
        .chain(studio.composing_target())
        .map(|target| {
            // The same shape as a reload's change outline.
            let b = target.bounds;
            let origin = place(f32::from(b.origin.x), f32::from(b.origin.y))
                - point(px(OUTLINE), px(OUTLINE));
            div()
                .absolute()
                .left(origin.x)
                .top(origin.y)
                .w(b.size.width * scale + px(OUTLINE * 2.))
                .h(b.size.height * scale + px(OUTLINE * 2.))
                .rounded(px(theme::RADIUS_SM))
                .border_1()
                .border_color(theme::ACCENT)
                .bg(theme::alpha(theme::ACCENT, 0.08))
                .into_any_element()
        });
    let pins = here().map(|(i, note)| {
        pin(i, note, place(note.x as f32, note.y as f32), studio, cx).into_any_element()
    });
    // The hovered pin's note, over every pin.
    let hovered = here()
        .filter(|(_, n)| studio.hot.as_deref() == Some(n.id.as_str()))
        .map(|(_, note)| {
            let at = place(note.x as f32, note.y as f32);
            let flip = f32::from(at.x) > f32::from(area.size.width) * 0.6;
            tooltip(note, at, flip).into_any_element()
        });
    // The new note's spot and its composer, over the pins.
    let composing = studio.composer.as_ref().into_iter().flat_map(|c| {
        let at = place(f32::from(c.at.x), f32::from(c.at.y));
        [
            spot(at).into_any_element(),
            composer::render(studio, c, at, area.size, cx).into_any_element(),
        ]
    });
    outlines
        .chain(pins)
        .chain(hovered)
        .chain(composing)
        .collect()
}

/// Where the note being written goes: an accent dot ringed in black.
fn spot(at: Point<Pixels>) -> impl IntoElement {
    const SIZE: f32 = 12.;
    div()
        .absolute()
        .left(at.x - px(SIZE / 2.))
        .top(at.y - px(SIZE / 2.))
        .size(px(SIZE))
        .rounded_full()
        .border_2()
        .border_color(theme::BG)
        .bg(theme::ACCENT)
        .shadow_md()
}

/// Note `i`'s pin, centred on `at`: its card's badge, and a section note's bar under it.
fn pin(
    i: usize,
    note: &Note,
    at: Point<Pixels>,
    studio: &Studio,
    cx: &Context<Studio>,
) -> impl IntoElement {
    let done = note.status == Status::Done;
    let lit = studio.lit(&note.id);
    let (hover_id, click_id) = (note.id.clone(), note.id.clone());
    div()
        .id(("pin", i))
        .absolute()
        .left(at.x - px(PIN / 2.))
        .top(at.y - px(PIN / 2.))
        .size(px(PIN))
        .cursor_pointer()
        // A press on a pin selects it; it doesn't reach the video and open the composer.
        .block_mouse_except_scroll()
        .on_hover(
            cx.listener(move |this, hovered: &bool, _, cx| {
                this.hover_note(&hover_id, *hovered, cx)
            }),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.show_note(&click_id, cx)))
        .child(badge(i, note, lit).size_full().shadow_md())
        .when(note.until().is_some(), |d| {
            d.child(
                section_mark()
                    .absolute()
                    .top(px(PIN + 3.))
                    .left(px(PIN / 2. - 6.))
                    .bg(theme::note(done, lit))
                    .shadow_md(),
            )
        })
}

/// A hovered pin's note (and reply, once answered), beside the pin at `at`; on its left when
/// `flip`.
fn tooltip(note: &Note, at: Point<Pixels>, flip: bool) -> impl IntoElement {
    const WIDTH: f32 = 260.;
    let done = note.status == Status::Done;
    let side = px(PIN / 2. + 6.);
    div()
        .absolute()
        .top(at.y - px(PIN / 2.))
        .map(|d| match flip {
            true => d.left(at.x - side - px(WIDTH)),
            false => d.left(at.x + side),
        })
        .w(px(WIDTH))
        .flex()
        .when(flip, |d| d.justify_end())
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .max_w_full()
                .px_3()
                .py_2()
                .rounded(px(theme::RADIUS))
                .border_1()
                .border_color(theme::LINE_STRONG)
                .bg(theme::alpha(theme::PANEL, 0.96))
                .shadow_md()
                .text_size(px(theme::SMALL))
                .child(div().line_clamp(3).child(note.note.clone()))
                .children(
                    note.reply
                        .clone()
                        .filter(|_| done)
                        .map(|reply| div().text_color(theme::MUTED).line_clamp(2).child(reply)),
                ),
        )
}

/// Outlines on the elements a reload changed (`changed`, in video px) on the frame drawn at `at`,
/// at `strength` from 1 (just reloaded) to 0.
fn paint_changed(
    changed: &[Bounds<Pixels>],
    strength: f32,
    video: Size<f32>,
    at: Bounds<Pixels>,
    window: &mut gpui::Window,
) {
    let scale = f32::from(at.size.width) / video.width;
    for b in changed {
        let bounds = Bounds::new(
            at.origin + point(b.origin.x * scale, b.origin.y * scale),
            size(b.size.width * scale, b.size.height * scale),
        )
        .dilate(px(OUTLINE));
        window.paint_quad(quad(
            bounds,
            px(theme::RADIUS_SM),
            theme::alpha(theme::ACCENT, 0.06 * strength),
            px(1.5),
            theme::alpha(theme::ACCENT, strength),
            BorderStyle::Solid,
        ));
    }
}

/// The quiet label on the video's corner while B shows the frame before the reload; `corner` is
/// the frame's top left in the canvas.
fn before_label(corner: Point<Pixels>) -> impl IntoElement {
    div()
        .absolute()
        .left(corner.x + px(12.))
        .top(corner.y + px(12.))
        .flex()
        .items_center()
        .gap_1p5()
        .px_2()
        .py_0p5()
        .rounded(px(theme::RADIUS_SM))
        .border_1()
        .border_color(theme::LINE_STRONG)
        .bg(theme::alpha(theme::PANEL, 0.9))
        .text_size(px(theme::SMALL))
        .text_color(theme::MUTED)
        .child(
            div()
                .size(px(6.))
                .rounded_full()
                .border_1()
                .border_color(theme::MUTED),
        )
        .child("Before")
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
