//! The `style` prop: camelCase CSS-like keys that override classes.
//! Numbers are px (degrees for `rotate`, `rotateX`, `rotateY` and `rotateZ`), except where CSS/React treat
//! them as unitless: `lineHeight` (multiple of the font size), `opacity`, `scale*`, `fontWeight`,
//! and `originX/Y` (fraction of the box). `blur` and `backdropBlur` are the CSS `blur()` length.
//! `perspectiveOrigin` is a CSS position string ("50% 0%", "top left"); `backfaceVisibility` is
//! "hidden" or "visible".

use std::cmp::Reverse;

use gpui::{BoxShadow, Hsla, TextShadow, point, px};
use serde_json::{Map, Value};

use super::class::origin_pair;
use super::color::css_color;
use super::{
    Axis, ColorProp, Corners, Diagnostic, Len, LenProp, NumProp, Parsed, Side, angle, css_len, num,
    ratio, suggest,
};

#[derive(Clone, Copy)]
enum Key {
    Len(LenProp),
    Num(NumProp),
    Color(ColorProp),
    Origin(Axis),
    BoxShadow,
    TextShadow,
    Blur,
    BackdropBlur,
    Perspective,
    PerspectiveOrigin,
    BackfaceVisibility,
}

const KEYS: &[(&str, Key)] = {
    use LenProp::*;
    use Side::{All, Bottom, Left, Right, Top};
    &[
        ("x", Key::Len(Translate(Axis::X))),
        ("y", Key::Len(Translate(Axis::Y))),
        ("rotate", Key::Num(NumProp::Rotate)),
        ("rotateX", Key::Num(NumProp::RotateX)),
        ("rotateY", Key::Num(NumProp::RotateY)),
        ("rotateZ", Key::Num(NumProp::RotateZ)),
        ("translateZ", Key::Len(TranslateZ)),
        ("perspective", Key::Perspective),
        ("perspectiveOrigin", Key::PerspectiveOrigin),
        ("backfaceVisibility", Key::BackfaceVisibility),
        ("scale", Key::Num(NumProp::Scale(Axis::Both))),
        ("scaleX", Key::Num(NumProp::Scale(Axis::X))),
        ("scaleY", Key::Num(NumProp::Scale(Axis::Y))),
        ("originX", Key::Origin(Axis::X)),
        ("originY", Key::Origin(Axis::Y)),
        ("opacity", Key::Num(NumProp::Opacity)),
        ("width", Key::Len(Size(Axis::X))),
        ("height", Key::Len(Size(Axis::Y))),
        ("left", Key::Len(Inset(Left))),
        ("top", Key::Len(Inset(Top))),
        ("right", Key::Len(Inset(Right))),
        ("bottom", Key::Len(Inset(Bottom))),
        ("backgroundColor", Key::Color(ColorProp::Background)),
        ("color", Key::Color(ColorProp::Text)),
        ("borderColor", Key::Color(ColorProp::Border)),
        ("fontSize", Key::Len(FontSize)),
        ("fontWeight", Key::Num(NumProp::FontWeight)),
        ("letterSpacing", Key::Len(LetterSpacing)),
        ("lineHeight", Key::Len(LineHeight)),
        ("borderRadius", Key::Len(Radius(Corners::All))),
        ("borderWidth", Key::Len(BorderWidth(All))),
        ("padding", Key::Len(Padding(All))),
        ("paddingX", Key::Len(Padding(Side::X))),
        ("paddingY", Key::Len(Padding(Side::Y))),
        ("paddingTop", Key::Len(Padding(Top))),
        ("paddingRight", Key::Len(Padding(Right))),
        ("paddingBottom", Key::Len(Padding(Bottom))),
        ("paddingLeft", Key::Len(Padding(Left))),
        ("margin", Key::Len(Margin(All))),
        ("marginX", Key::Len(Margin(Side::X))),
        ("marginY", Key::Len(Margin(Side::Y))),
        ("marginTop", Key::Len(Margin(Top))),
        ("marginRight", Key::Len(Margin(Right))),
        ("marginBottom", Key::Len(Margin(Bottom))),
        ("marginLeft", Key::Len(Margin(Left))),
        ("gap", Key::Len(Gap(Axis::Both))),
        ("columnGap", Key::Len(Gap(Axis::X))),
        ("rowGap", Key::Len(Gap(Axis::Y))),
        ("boxShadow", Key::BoxShadow),
        ("textShadow", Key::TextShadow),
        ("blur", Key::Blur),
        ("backdropBlur", Key::BackdropBlur),
    ]
};

/// Well-known keys that aren't supported, with what to use instead.
const HINTS: &[(&str, &str)] = &[
    (
        "zIndex",
        "z-index isn't supported; later siblings paint on top",
    ),
    (
        "transform",
        "use the x, y, translateZ, rotate, rotateX, rotateY, rotateZ, scale and originX/originY keys",
    ),
    ("translateX", "use x"),
    ("translateY", "use y"),
    (
        "background",
        "use backgroundColor, or bg-linear-* classes for gradients",
    ),
    (
        "backgroundImage",
        "use bg-linear-* classes, or an absolute <img>",
    ),
    (
        "transition",
        "CSS transitions don't run in video; animate with t",
    ),
    (
        "animation",
        "CSS animations don't run in video; animate with t",
    ),
    (
        "filter",
        "only blur is supported: use the blur key, e.g. blur: 8",
    ),
    (
        "backdropFilter",
        "only blur is supported: use the backdropBlur key, e.g. backdropBlur: 24",
    ),
];

fn lookup_key(name: &str) -> Option<Key> {
    use LenProp::*;
    use Side::{All, Bottom, Left, Right, Top};
    Some(match name {
        "x" => Key::Len(Translate(Axis::X)),
        "y" => Key::Len(Translate(Axis::Y)),
        "rotate" => Key::Num(NumProp::Rotate),
        "rotateX" => Key::Num(NumProp::RotateX),
        "rotateY" => Key::Num(NumProp::RotateY),
        "rotateZ" => Key::Num(NumProp::RotateZ),
        "translateZ" => Key::Len(TranslateZ),
        "perspective" => Key::Perspective,
        "perspectiveOrigin" => Key::PerspectiveOrigin,
        "backfaceVisibility" => Key::BackfaceVisibility,
        "scale" => Key::Num(NumProp::Scale(Axis::Both)),
        "scaleX" => Key::Num(NumProp::Scale(Axis::X)),
        "scaleY" => Key::Num(NumProp::Scale(Axis::Y)),
        "originX" => Key::Origin(Axis::X),
        "originY" => Key::Origin(Axis::Y),
        "opacity" => Key::Num(NumProp::Opacity),
        "width" => Key::Len(Size(Axis::X)),
        "height" => Key::Len(Size(Axis::Y)),
        "left" => Key::Len(Inset(Left)),
        "top" => Key::Len(Inset(Top)),
        "right" => Key::Len(Inset(Right)),
        "bottom" => Key::Len(Inset(Bottom)),
        "backgroundColor" => Key::Color(ColorProp::Background),
        "color" => Key::Color(ColorProp::Text),
        "borderColor" => Key::Color(ColorProp::Border),
        "fontSize" => Key::Len(FontSize),
        "fontWeight" => Key::Num(NumProp::FontWeight),
        "letterSpacing" => Key::Len(LetterSpacing),
        "lineHeight" => Key::Len(LineHeight),
        "borderRadius" => Key::Len(Radius(Corners::All)),
        "borderWidth" => Key::Len(BorderWidth(All)),
        "padding" => Key::Len(Padding(All)),
        "paddingX" => Key::Len(Padding(Side::X)),
        "paddingY" => Key::Len(Padding(Side::Y)),
        "paddingTop" => Key::Len(Padding(Top)),
        "paddingRight" => Key::Len(Padding(Right)),
        "paddingBottom" => Key::Len(Padding(Bottom)),
        "paddingLeft" => Key::Len(Padding(Left)),
        "margin" => Key::Len(Margin(All)),
        "marginX" => Key::Len(Margin(Side::X)),
        "marginY" => Key::Len(Margin(Side::Y)),
        "marginTop" => Key::Len(Margin(Top)),
        "marginRight" => Key::Len(Margin(Right)),
        "marginBottom" => Key::Len(Margin(Bottom)),
        "marginLeft" => Key::Len(Margin(Left)),
        "gap" => Key::Len(Gap(Axis::Both)),
        "columnGap" => Key::Len(Gap(Axis::X)),
        "rowGap" => Key::Len(Gap(Axis::Y)),
        "boxShadow" => Key::BoxShadow,
        "textShadow" => Key::TextShadow,
        "blur" => Key::Blur,
        "backdropBlur" => Key::BackdropBlur,
        _ => return None,
    })
}

fn key_rank(key: Option<Key>) -> u8 {
    match key {
        Some(Key::Len(prop)) => prop.rank(),
        Some(Key::Num(prop)) => prop.rank(),
        _ => 1,
    }
}

pub(super) fn apply(out: &mut Parsed, style: &Map<String, Value>) {
    if style.is_empty() {
        return;
    }
    if style.len() == 1 {
        let (name, value) = style.iter().next().unwrap();
        let result = match lookup_key(name) {
            Some(key) => apply_key(out, key, value),
            None => Err(unknown_key(name)),
        };
        if let Err(message) = result {
            out.diagnostics.push(Diagnostic {
                input: format!("style.{name}: {value}"),
                message,
            });
        }
        return;
    }
    let mut needs_sort = false;
    let mut entries: Vec<_> = style
        .iter()
        .map(|(name, value)| {
            let key = lookup_key(name);
            if key_rank(key) > 1 {
                needs_sort = true;
            }
            (name, value, key)
        })
        .collect();
    if needs_sort {
        // Broader keys first, so `paddingTop` beats `padding` whatever the order.
        entries.sort_by_key(|(_, _, key)| Reverse(key_rank(*key)));
    }
    for (name, value, key) in entries {
        let result = match key {
            Some(key) => apply_key(out, key, value),
            None => Err(unknown_key(name)),
        };
        if let Err(message) = result {
            out.diagnostics.push(Diagnostic {
                input: format!("style.{name}: {value}"),
                message,
            });
        }
    }
}

fn unknown_key(name: &str) -> String {
    if let Some((_, hint)) = HINTS.iter().find(|(k, _)| *k == name) {
        return (*hint).into();
    }
    match suggest(name, KEYS.iter().map(|(k, _)| *k)) {
        Some(k) => format!("unknown style key; did you mean {k}?"),
        None => "unknown style key; use a class instead".into(),
    }
}

fn apply_key(out: &mut Parsed, key: Key, value: &Value) -> Result<(), String> {
    match key {
        Key::Len(prop) => {
            let len = match (prop, value) {
                (LenProp::LineHeight, Value::Number(n)) => n.as_f64().map(|n| Len::Frac(n as f32)),
                (_, Value::Number(n)) => n.as_f64().map(|n| Len::Px(n as f32)),
                (LenProp::LineHeight, Value::String(s)) => {
                    num(s).map(Len::Frac).or_else(|| css_len(s))
                }
                (_, Value::String(s)) => css_len(s),
                _ => None,
            }
            .ok_or("expected a number (px) or a CSS length like \"2rem\" or \"50%\"")?;
            out.set_len(prop, len)
        }
        Key::Num(prop) => {
            let n = match (prop, value) {
                (_, Value::Number(n)) => n.as_f64().map(|n| n as f32),
                (
                    NumProp::Rotate | NumProp::RotateX | NumProp::RotateY | NumProp::RotateZ,
                    Value::String(s),
                ) => angle(s),
                (NumProp::FontWeight, Value::String(s)) => match s.as_str() {
                    "normal" => Some(400.),
                    "bold" => Some(700.),
                    s => num(s),
                },
                (_, Value::String(s)) => ratio(s),
                _ => None,
            }
            .ok_or("expected a number")?;
            out.set_num(prop, n);
            Ok(())
        }
        Key::Color(prop) => {
            let color = value.as_str().and_then(css_color).ok_or(
                "expected a color: #rrggbb, rgb(), hsl(), oklch() or a palette name like red-500",
            )?;
            out.set_color(prop, color);
            Ok(())
        }
        Key::Origin(axis) => {
            let fraction = match value {
                Value::Number(n) => n.as_f64().map(|n| n as f32),
                Value::String(s) => match s.as_str() {
                    "left" | "top" => Some(0.),
                    "center" => Some(0.5),
                    "right" | "bottom" => Some(1.),
                    s => ratio(s),
                },
                _ => None,
            }
            .ok_or("expected a fraction of the box (0.5), a percentage, or left/center/right")?;
            let [x, y] = axis.axes();
            if x {
                out.transform.origin_x = fraction;
            }
            if y {
                out.transform.origin_y = fraction;
            }
            Ok(())
        }
        Key::Perspective => {
            out.transform.perspective = match value {
                Value::String(s) if s == "none" => None,
                _ => Some(
                    match value {
                        Value::Number(n) => n.as_f64().map(|n| n as f32),
                        Value::String(s) => match css_len(s) {
                            Some(Len::Px(v)) => Some(v),
                            _ => None,
                        },
                        _ => None,
                    }
                    .filter(|distance| *distance > 0.)
                    .ok_or("expected a distance in px (a number, or a string like \"800px\"), or \"none\"")?,
                ),
            };
            Ok(())
        }
        Key::PerspectiveOrigin => {
            out.transform.perspective_origin = value
                .as_str()
                .and_then(origin_pair)
                .ok_or("expected a CSS position like \"50% 0%\" or \"top left\"")?;
            Ok(())
        }
        Key::BackfaceVisibility => {
            out.transform.backface_hidden = match value.as_str() {
                Some("hidden") => true,
                Some("visible") => false,
                _ => return Err("expected \"hidden\" or \"visible\"".into()),
            };
            Ok(())
        }
        Key::BoxShadow => {
            let s = value.as_str().ok_or("expected a CSS box-shadow string")?;
            out.refinement.box_shadow = Some(box_shadow(s)?);
            Ok(())
        }
        Key::TextShadow => {
            let s = value.as_str().ok_or("expected a CSS text-shadow string")?;
            out.refinement.text.text_shadow = Some(text_shadow(s)?);
            Ok(())
        }
        Key::Blur | Key::BackdropBlur => {
            let radius = match value {
                Value::Number(n) => n.as_f64().map(|n| n as f32),
                Value::String(s) => match css_len(s) {
                    Some(Len::Px(v)) => Some(v),
                    _ => None,
                },
                _ => None,
            }
            .filter(|radius| *radius >= 0.)
            .ok_or("expected a length in px (a number, or a string like \"8px\")")?;
            match key {
                Key::Blur => out.refinement.blur = Some(px(radius)),
                _ => out.refinement.backdrop_blur = Some(px(radius)),
            }
            Ok(())
        }
    }
}

/// CSS `text-shadow`: `none`, or comma-separated `x y [blur] [color]` layers. Text shadows have
/// no spread or inset.
pub(super) fn text_shadow(s: &str) -> Result<Vec<TextShadow>, String> {
    if s.trim() == "none" {
        return Ok(Vec::new());
    }
    split_top_level(s, ',')
        .map(|layer| {
            let shadow = shadow_layer(layer)?;
            if shadow.inset || shadow.spread_radius != px(0.) {
                return Err(format!(
                    "text shadow '{layer}' can't have a spread or inset"
                ));
            }
            Ok(TextShadow {
                color: shadow.color,
                offset: shadow.offset,
                blur_radius: shadow.blur_radius,
            })
        })
        .collect()
}

/// A CSS text shadow as GPUI draws it: its `blur_radius` is the Gaussian sigma, half the CSS
/// blur radius, as for box shadows.
pub(super) fn gpui_text_shadow([x, y, blur]: [f32; 3], color: Hsla) -> TextShadow {
    TextShadow {
        color,
        offset: point(px(x), px(y)),
        blur_radius: px(blur / 2.),
    }
}

/// CSS `box-shadow`: `none`, or comma-separated `[inset] x y [blur [spread]] [color]` layers.
pub(super) fn box_shadow(s: &str) -> Result<Vec<BoxShadow>, String> {
    if s.trim() == "none" {
        return Ok(Vec::new());
    }
    split_top_level(s, ',').map(shadow_layer).collect()
}

fn shadow_layer(layer: &str) -> Result<BoxShadow, String> {
    let mut inset = false;
    let mut color = None;
    let mut lengths = Vec::new();
    for part in split_top_level(layer, ' ') {
        if part == "inset" {
            inset = true;
        } else if let Some(Len::Px(v)) = css_len(part) {
            lengths.push(v);
        } else {
            color =
                Some(css_color(part).ok_or_else(|| format!("can't parse shadow part '{part}'"))?);
        }
    }
    let [x, y, blur, spread] = match lengths.as_slice() {
        [x, y] => [*x, *y, 0., 0.],
        [x, y, blur] => [*x, *y, *blur, 0.],
        [x, y, blur, spread] => [*x, *y, *blur, *spread],
        _ => {
            return Err(format!(
                "shadow '{layer}' needs 2 to 4 lengths (x y blur spread)"
            ));
        }
    };
    Ok(gpui_shadow(
        [x, y, blur, spread],
        color.unwrap_or_else(gpui::black),
        inset,
    ))
}

/// A CSS shadow as GPUI draws it: GPUI's `blur_radius` is the Gaussian sigma, while a CSS blur
/// radius is twice the sigma.
pub(super) fn gpui_shadow([x, y, blur, spread]: [f32; 4], color: Hsla, inset: bool) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(x), px(y)),
        blur_radius: px(blur / 2.),
        spread_radius: px(spread),
        inset,
    }
}

/// Splits on `sep` (or any whitespace when `sep` is a space) outside parentheses.
fn split_top_level(s: &str, sep: char) -> impl Iterator<Item = &str> {
    let mut depth = 0i32;
    let mut start = 0;
    let mut parts = Vec::new();
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            c if depth == 0 && (c == sep || (sep == ' ' && c.is_whitespace())) => {
                parts.push(&s[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts.into_iter().map(str::trim).filter(|p| !p.is_empty())
}
