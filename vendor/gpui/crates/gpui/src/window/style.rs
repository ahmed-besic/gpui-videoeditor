#[cfg(debug_assertions)]
use crate::BorderStyle;
use crate::{
    App, Bounds, Corners, Edges, Fill, Hsla, Pixels, Style, Window, color::BackgroundTag, quad,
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
    /// or a `group_opacity`, all of it is composited together, over its backdrop blur: that
    /// reads what's behind the element, so it stays out of the element's own layer, which
    /// starts empty.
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
            window.paint_quad(quad(
                bounds,
                corner_radii,
                background_color.unwrap_or_default(),
                Edges::default(),
                border_color,
                self.border_style,
            ));
        }

        window.paint_inset_shadows(bounds, corner_radii, &self.box_shadow);

        continuation(window, cx);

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

    fn is_border_visible(&self) -> bool {
        self.border_color
            .is_some_and(|color| !color.is_transparent())
            && self.border_widths.any(|length| !length.is_zero())
    }
}
