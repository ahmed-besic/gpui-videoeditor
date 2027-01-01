use crate::{
    App, BorderStyle, Bounds, Corners, Edges, Fill, Hsla, Overflow, Pixels, Style, Window,
    color::BackgroundTag, px, quad,
};

/// Use this struct for interfacing with the 'debug_below' styling from your own elements.
/// If a parent element has this style set on it, then this struct will be set as a global in
/// GPUI.
#[cfg(debug_assertions)]
pub struct DebugBelow;

#[cfg(debug_assertions)]
impl crate::Global for DebugBelow {}

impl Style {
    /// Paints the background of an element styled with this style, and calls `continuation`
    /// to paint its content before the border. With a `blur`, a `color_filter`, a `blend_mode`
    /// or a `group_opacity`, or where it `moves_as_one`, all of it is composited together, over
    /// its backdrop blur: that reads what's behind the element, so it stays out of the
    /// element's own layer, which starts empty.
    pub fn paint(
        &self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
        continuation: impl FnOnce(&mut Window, &mut App),
    ) {
        let corner_radii = self.corner_radii(bounds, window.rem_size());
        window.paint_backdrop_blur(bounds, corner_radii, self.backdrop_blur);
        window.paint_filtered(
            bounds,
            self.blur,
            self.color_filter,
            self.blend_mode,
            self.group_opacity,
            |window| self.paint_unblurred(bounds, corner_radii, window, cx, continuation),
        )
    }

    fn corner_radii(&self, bounds: Bounds<Pixels>, rem_size: Pixels) -> Corners<Pixels> {
        self.corner_radii
            .to_pixels(rem_size)
            .clamp_radii_for_quad_size(bounds.size)
    }

    fn paint_unblurred(
        &self,
        bounds: Bounds<Pixels>,
        corner_radii: Corners<Pixels>,
        window: &mut Window,
        cx: &mut App,
        continuation: impl FnOnce(&mut Window, &mut App),
    ) {
        #[cfg(debug_assertions)]
        if self.debug_below {
            cx.set_global(DebugBelow)
        }

        #[cfg(debug_assertions)]
        if self.debug || cx.has_global::<DebugBelow>() {
            window.paint_quad(crate::outline(bounds, crate::red(), BorderStyle::default()));
        }

        let rem_size = window.rem_size();
        window.paint_drop_shadows(bounds, corner_radii, &self.box_shadow);

        let background_color = self.background.as_ref().and_then(Fill::color);
        if background_color.is_some_and(|color| !color.is_transparent()) {
            let mut border_color = match background_color {
                Some(color) => match color.tag {
                    BackgroundTag::Solid
                    | BackgroundTag::PatternSlash
                    | BackgroundTag::Checkerboard => color.solid,

                    BackgroundTag::LinearGradient
                    | BackgroundTag::MultiStopLinearGradient
                    | BackgroundTag::RadialGradient => color
                        .colors
                        .first()
                        .map(|stop| stop.color)
                        .unwrap_or_default(),
                },
                None => Hsla::default(),
            };
            border_color.a = 0.;
            // Under a solid border it ends up to a pixel early: where the edge both would have
            // lies between pixels, it would show outside the border.
            let hidden = self.border_style == BorderStyle::Solid
                && self.border_color.is_some_and(|color| color.is_opaque());
            let inset = if hidden {
                let widths = self.border_widths.to_pixels(rem_size);
                let narrowest = (widths.top.min(widths.right)).min(widths.bottom.min(widths.left));
                (narrowest / 2.).min(px(1.) / window.scale_factor())
            } else {
                px(0.)
            };
            window.paint_quad(quad(
                bounds.inset(inset),
                corner_radii.map(|radius| (*radius - inset).max(px(0.))),
                background_color.unwrap_or_default(),
                Edges::default(),
                border_color,
                self.border_style,
            ));
        }

        window.paint_inset_shadows(bounds, corner_radii, &self.box_shadow);

        match self.rounded_overflow(bounds, corner_radii, rem_size) {
            Some((bounds, radii)) => {
                window.paint_rounded_clip(bounds, radii, |window| continuation(window, cx))
            }
            None => continuation(window, cx),
        }

        if self.is_border_visible() {
            let border_widths = self.border_widths.to_pixels(rem_size);
            let mut background = self.border_color.unwrap_or_default();
            background.a = 0.;
            window.paint_quad(quad(
                bounds,
                corner_radii,
                background,
                border_widths,
                self.border_color.unwrap_or_default(),
                self.border_style,
            ));
        }

        #[cfg(debug_assertions)]
        if self.debug_below {
            cx.remove_global::<DebugBelow>();
        }
    }

    /// The box that [`Style::rounded_clip`] clips this element's content to, inside its border,
    /// with its corner radii, if any of them is rounded.
    fn rounded_overflow(
        &self,
        bounds: Bounds<Pixels>,
        corner_radii: Corners<Pixels>,
        rem_size: Pixels,
    ) -> Option<(Bounds<Pixels>, Corners<Pixels>)> {
        let visible = [self.overflow.x, self.overflow.y].contains(&Overflow::Visible);
        if !self.rounded_clip || visible {
            return None;
        }
        let inner = self.overflow_mask(bounds, rem_size)?.bounds;
        let (left, top) = (inner.left() - bounds.left(), inner.top() - bounds.top());
        let right = bounds.right() - inner.right();
        let bottom = bounds.bottom() - inner.bottom();
        let within = |radius: Pixels, a: Pixels, b: Pixels| (radius - a.max(b)).max(px(0.));
        let radii = Corners {
            top_left: within(corner_radii.top_left, left, top),
            top_right: within(corner_radii.top_right, right, top),
            bottom_right: within(corner_radii.bottom_right, right, bottom),
            bottom_left: within(corner_radii.bottom_left, left, bottom),
        };
        (radii != Corners::default()).then_some((inner, radii))
    }

    /// Tells the window where this element's boxes are, for an ancestor that `moves_as_one`.
    pub(crate) fn note_boxes(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let has_border = self.is_border_visible();
        let background = self.background.as_ref().and_then(Fill::color);
        if has_border || background.is_some_and(|color| !color.is_transparent()) {
            window.note_box(bounds);
        }
        if has_border {
            // What fills the element touches its border from inside.
            let widths = self.border_widths.to_pixels(window.rem_size());
            window.note_box(bounds.extend(widths.map(|width| -*width)));
        }
    }

    fn is_border_visible(&self) -> bool {
        self.border_color
            .is_some_and(|color| !color.is_transparent())
            && self.border_widths.any(|length| !length.is_zero())
    }
}
