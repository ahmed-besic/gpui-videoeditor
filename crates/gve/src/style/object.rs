//! The `style` prop: camelCase CSS-like keys that override classes.
//! Numbers are px (degrees for `rotate`, `rotateX`, `rotateY` and `rotateZ`), except where CSS/React treat
//! them as unitless: `lineHeight` (multiple of the font size), `opacity`, `scale*`, `fontWeight`,
//! and `originX/Y` (fraction of the box). `blur` and `backdropBlur` are the CSS `blur()` length;
//! `brightness`, `contrast`, `grayscale` and `saturate` are the CSS filter amounts (1 = 100%).
//! `perspectiveOrigin` is a CSS position string ("50% 0%", "top left"); `backfaceVisibility` is
//! "hidden" or "visible". `objectPosition` is a CSS position string too ("30% 20%", "0px 40px").
//! `mixBlendMode` is "normal", "screen" or "multiply". `zIndex` is a whole number.

use std::cmp::Reverse;

use gpui::{BlendMode, BoxShadow, Hsla, TextShadow, point, px};
use serde_json::{Map, Value};

use super::class::{object_position, origin_pair};
use super::color::css_color;
use super::{
    Axis, ColorProp, Corners, Diagnostic, Len, LenProp, LenProp::Radius, NumProp, Parsed, Side,
    angle, css_len, num, ratio, suggest,
};

#[derive(Clone, Copy)]
enum Key {
    Len(LenProp),
    Num(NumProp),
    Color(ColorProp),
    Origin(Axis),
    ObjectPosition,
    BoxShadow,
    TextShadow,
    Blur,
    BackdropBlur,
    Perspective,
    PerspectiveOrigin,
    BackfaceVisibility,
    MixBlendMode,
    ZIndex,
}

/// Sorted by key name for binary search; used for both lookup and unknown-key suggestions.
const KEYS: &[(&str, Key)] = {
    use LenProp::*;
    use Side::{All, Bottom, Left, Right, Top};
    &[
        ("backdropBlur", Key::BackdropBlur),
        ("backfaceVisibility", Key::BackfaceVisibility),
        ("backgroundColor", Key::Color(ColorProp::Background)),
        ("blur", Key::Blur),
        (
            "borderBottomLeftRadius",
            Key::Len(Radius(Corners::BottomLeft)),
        ),
        (
            "borderBottomRightRadius",
            Key::Len(Radius(Corners::BottomRight)),
        ),
        ("borderColor", Key::Color(ColorProp::Border)),
        ("borderRadius", Key::Len(Radius(Corners::All))),
        ("borderTopLeftRadius", Key::Len(Radius(Corners::TopLeft))),
        ("borderTopRightRadius", Key::Len(Radius(Corners::TopRight))),
        ("borderWidth", Key::Len(BorderWidth(All))),
        ("bottom", Key::Len(Inset(Bottom))),
        ("boxShadow", Key::BoxShadow),
        ("brightness", Key::Num(NumProp::Brightness)),
        ("color", Key::Color(ColorProp::Text)),
        ("columnGap", Key::Len(Gap(Axis::X))),
        ("contrast", Key::Num(NumProp::Contrast)),
        ("fontSize", Key::Len(FontSize)),
        ("fontWeight", Key::Num(NumProp::FontWeight)),
        ("gap", Key::Len(Gap(Axis::Both))),
        ("grayscale", Key::Num(NumProp::Grayscale)),
        ("height", Key::Len(Size(Axis::Y))),
        ("left", Key::Len(Inset(Left))),
        ("letterSpacing", Key::Len(LetterSpacing)),
        ("lineHeight", Key::Len(LineHeight)),
        ("margin", Key::Len(Margin(All))),
        ("marginBottom", Key::Len(Margin(Bottom))),
        ("marginLeft", Key::Len(Margin(Left))),
        ("marginRight", Key::Len(Margin(Right))),
        ("marginTop", Key::Len(Margin(Top))),
        ("marginX", Key::Len(Margin(Side::X))),
        ("marginY", Key::Len(Margin(Side::Y))),
        ("mixBlendMode", Key::MixBlendMode),
        ("objectPosition", Key::ObjectPosition),
        ("opacity", Key::Num(NumProp::Opacity)),
        ("originX", Key::Origin(Axis::X)),
        ("originY", Key::Origin(Axis::Y)),
        ("padding", Key::Len(Padding(All))),
        ("paddingBottom", Key::Len(Padding(Bottom))),
        ("paddingLeft", Key::Len(Padding(Left))),
        ("paddingRight", Key::Len(Padding(Right))),
        ("paddingTop", Key::Len(Padding(Top))),
        ("paddingX", Key::Len(Padding(Side::X))),
        ("paddingY", Key::Len(Padding(Side::Y))),
        ("perspective", Key::Perspective),
        ("perspectiveOrigin", Key::PerspectiveOrigin),
        ("right", Key::Len(Inset(Right))),
        ("rotate", Key::Num(NumProp::Rotate)),
        ("rotateX", Key::Num(NumProp::RotateX)),
        ("rotateY", Key::Num(NumProp::RotateY)),
        ("rotateZ", Key::Num(NumProp::RotateZ)),
        ("rowGap", Key::Len(Gap(Axis::Y))),
        ("saturate", Key::Num(NumProp::Saturate)),
        ("scale", Key::Num(NumProp::Scale(Axis::Both))),
        ("scaleX", Key::Num(NumProp::Scale(Axis::X))),
        ("scaleY", Key::Num(NumProp::Scale(Axis::Y))),
        ("textShadow", Key::TextShadow),
        ("top", Key::Len(Inset(Top))),
        ("translateZ", Key::Len(TranslateZ)),
        ("width", Key::Len(Size(Axis::X))),
        ("x", Key::Len(Translate(Axis::X))),
        ("y", Key::Len(Translate(Axis::Y))),
        ("zIndex", Key::ZIndex),
    ]
};

const _: () = {
    let mut i = 1;
    while i < KEYS.len() {
        let a = KEYS[i - 1].0.as_bytes();
        let b = KEYS[i].0.as_bytes();
        let mut j = 0;
        let len = if a.len() < b.len() { a.len() } else { b.len() };
        let mut lt = a.len() < b.len();
        while j < len {
            if a[j] != b[j] {
                lt = a[j] < b[j];
                break;
            }
            j += 1;
        }
        assert!(lt, "KEYS must stay sorted for binary_search_by_key");
        i += 1;
    }
};

/// Well-known keys that aren't supported, with what to use instead.
const HINTS: &[(&str, &str)] = &[
    (
        "transform",
        "use the x, y, translateZ, rotate, rotateX, rotateY, rotateZ, scale and originX/originY keys",
    ),
    ("translateX", "use x"),
    ("translateY", "use y"),
    (
        "background",
        "use backgroundColor, or bg-linear-*/bg-radial-* classes for gradients",
    ),
    (
        "backgroundImage",
        "use bg-linear-*/bg-radial-* classes, or an absolute <img>",
    ),
    (
        "textAlign",
        "use the text-left, text-center or text-right class",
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
        "use the blur, brightness, contrast, grayscale and saturate keys, e.g. blur: 8, \
         brightness: 0.75",
    ),
    (
        "backdropFilter",
        "only blur is supported: use the backdropBlur key, e.g. backdropBlur: 24",
    ),
];

fn lookup_key(name: &str) -> Option<Key> {
    KEYS.binary_search_by_key(&name, |(k, _)| *k)
        .ok()
        .map(|i| KEYS[i].1)
}

fn key_rank(key: Option<Key>) -> u8 {
    match key {
        Some(Key::Len(prop)) => prop.rank(),
        Some(Key::Num(prop)) => prop.rank(),
        _ => 1,
    }
}

fn apply_one(out: &mut Parsed, name: &str, value: &Value, key: Option<Key>) {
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

pub(super) fn apply(out: &mut Parsed, style: &Map<String, Value>) {
    if style.is_empty() {
        return;
    }
    let needs_sort = style.len() > 1 && style.keys().any(|k| key_rank(lookup_key(k)) > 1);
    if !needs_sort {
        for (name, value) in style {
            apply_one(out, name, value, lookup_key(name));
        }
        return;
    }
    let mut entries: Vec<_> = style
        .iter()
        .map(|(name, value)| (name, value, lookup_key(name)))
        .collect();
    // Broader keys first, so `paddingTop` beats `padding` whatever the order.
    entries.sort_by_key(|(_, _, key)| Reverse(key_rank(*key)));
    for (name, value, key) in entries {
        apply_one(out, name, value, key);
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
        Key::Len(Radius(Corners::All))
            if value
                .as_str()
                .is_some_and(|s| s.split_whitespace().nth(1).is_some()) =>
        {
            let lengths: Vec<_> = value
                .as_str()
                .into_iter()
                .flat_map(str::split_whitespace)
                .collect();
            border_radius(out, &lengths)
        }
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
        Key::ObjectPosition => {
            out.object_position =
                Some(value.as_str().and_then(object_position).ok_or(
                    "expected a CSS position like \"30% 20%\", \"0px 40px\" or \"top left\"",
                )?);
            Ok(())
        }
        Key::MixBlendMode => {
            out.refinement.blend_mode = Some(match value.as_str() {
                Some("normal") => BlendMode::Normal,
                Some("screen") => BlendMode::Screen,
                Some("multiply") => BlendMode::Multiply,
                _ => return Err("expected \"normal\", \"screen\" or \"multiply\"".into()),
            });
            Ok(())
        }
        Key::ZIndex => {
            out.z_index = match value {
                Value::Number(n) => n.as_i64().and_then(|n| n.try_into().ok()),
                Value::String(s) => s.parse().ok(),
                _ => None,
            }
            .ok_or("expected a whole number")?;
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

/// CSS `border-radius` with 2–4 lengths, clockwise from top-left; a missing corner copies the
/// opposite one.
fn border_radius(out: &mut Parsed, lengths: &[&str]) -> Result<(), String> {
    let [tl, tr, br, bl] = match *lengths {
        [a, b] => [a, b, a, b],
        [a, b, c] => [a, b, c, b],
        [a, b, c, d] => [a, b, c, d],
        _ => {
            return Err(
                "expected 1 to 4 lengths (top-left top-right bottom-right bottom-left)".into(),
            );
        }
    };
    // Parse every length before setting any: like CSS, one bad value drops the whole declaration.
    let len = |length: &str| css_len(length).ok_or_else(|| format!("can't parse '{length}' as a length"));
    let lens = [len(tl)?, len(tr)?, len(br)?, len(bl)?];
    let corners = [Corners::TopLeft, Corners::TopRight, Corners::BottomRight, Corners::BottomLeft];
    for (corner, len) in corners.into_iter().zip(lens) {
        out.set_len(Radius(corner), len)?;
    }
    Ok(())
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
pub(super) fn split_top_level(s: &str, sep: char) -> impl Iterator<Item = &str> {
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
