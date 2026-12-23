//! Tailwind v4 class strings.

use std::cmp::Reverse;

use gpui::{
    AlignContent, AlignItems, BlendMode, BorderStyle, BoxShadow, ColorSpace, Display,
    FlexDirection, FlexWrap, FontFeatureTag, FontFeatures, FontStyle, GridPlacement, GridTemplate,
    GridTemplateMinSize, GridTrack, Hsla, MAX_GRADIENT_STOPS, Overflow, Position,
    StrikethroughStyle, TextAlign, TextOverflow, TextShadow, UnderlineStyle, Visibility,
    WhiteSpace, linear_color_stop, linear_gradient_stops, px, radial_gradient,
};

use super::color::{class_color, css_color, is_legacy, modifier_alpha, over, split_modifier};
use super::object::{gpui_shadow, gpui_text_shadow, split_top_level};
use super::{
    Axis::{self, Both, X, Y},
    ColorProp, Corner, Corners, Diagnostic, Gradient, GradientDirection, GradientShape,
    GradientStop, Len, LenProp, NumProp, ObjectFit, Offset, Parsed, Side, TextTransform,
    WhiteSpaceCollapse, angle, css_len, farthest_corner, num, ratio, suggest,
};

pub(super) fn parse(class: &str) -> Parsed {
    let mut state = State::default();
    let mut resolved = Vec::new();
    for token in class.split_whitespace() {
        match resolve(token) {
            Ok(class) => resolved.push((token, class)),
            Err(message) => state.diagnose(token, message),
        }
    }
    resolved.sort_by_key(|(_, class)| Reverse(class.rank()));
    for (token, class) in resolved {
        let result = match class {
            Class::Static { apply, .. } => {
                apply(&mut state.out);
                Ok(())
            }
            Class::Rule {
                rule,
                value,
                negative,
            } => state.apply(rule, value, negative),
        };
        if let Err(message) = result {
            state.diagnose(token, message);
        }
    }
    state.finish()
}

enum Class<'a> {
    Static {
        apply: fn(&mut Parsed),
        rank: u8,
    },
    Rule {
        rule: Rule,
        value: &'a str,
        negative: bool,
    },
}

impl Class<'_> {
    fn rank(&self) -> u8 {
        match self {
            Class::Static { rank, .. } => *rank,
            Class::Rule { rule, .. } => match rule {
                Rule::Len(prop) => prop.rank(),
                Rule::Border(side) => LenProp::BorderWidth(*side).rank(),
                Rule::Num(prop) => prop.rank(),
                // Sets the clamp and both overflow axes.
                Rule::LineClamp => 3,
                _ => 1,
            },
        }
    }
}

#[derive(Clone, Copy)]
enum Rule {
    Len(LenProp),
    Num(NumProp),
    Border(Side),
    Text,
    Font,
    Bg,
    /// `bg-linear-*` (v4); `legacy` is v3's `bg-gradient-to-*`.
    Linear {
        legacy: bool,
    },
    /// `bg-radial-*`.
    Radial,
    /// Gradient stop: 0 = `from-*`, 1 = `via-*`, 2 = `to-*`.
    Stop(usize),
    Shadow,
    Leading,
    Tracking,
    Origin,
    /// `object-*` positions (`object-cover` etc. are statics).
    ObjectPosition,
    GridCols,
    GridRows,
    ColSpan,
    RowSpan,
    LineClamp,
    Aspect,
    /// `perspective-*`: how far the viewer is from the children.
    Perspective,
    PerspectiveOrigin,
    /// `backdrop-blur-*`: what's behind the element, within its rounded box.
    BackdropBlur,
    /// `blur-*`: the element and its children.
    Blur,
    TextShadow,
    /// `font-features-[…]` and `[font-feature-settings:…]`: OpenType features.
    FontFeatures,
    ZIndex,
}

impl Rule {
    fn allows_negative(self) -> bool {
        matches!(
            self,
            Rule::Len(
                LenProp::Margin(_)
                    | LenProp::Inset(_)
                    | LenProp::Translate(_)
                    | LenProp::TranslateZ
            ) | Rule::Num(
                NumProp::Rotate
                    | NumProp::RotateX
                    | NumProp::RotateY
                    | NumProp::RotateZ
                    | NumProp::Scale(_)
            ) | Rule::Linear { legacy: false }
                | Rule::Tracking
                | Rule::ZIndex
        )
    }
}

/// Utility prefixes; a bare prefix (`border`, `rounded`, `shadow`, `grow`) gets value "".
const RULES: &[(&str, Rule)] = {
    use LenProp::*;
    use NumProp::{
        Brightness, Contrast, Grayscale, Grow, Opacity, Rotate, RotateX, RotateY, RotateZ,
        Saturate, Scale, Shrink,
    };
    use Side::{All, Bottom, Left, Right, Top};
    &[
        ("p", Rule::Len(Padding(All))),
        ("px", Rule::Len(Padding(Side::X))),
        ("py", Rule::Len(Padding(Side::Y))),
        ("pt", Rule::Len(Padding(Top))),
        ("pr", Rule::Len(Padding(Right))),
        ("pb", Rule::Len(Padding(Bottom))),
        ("pl", Rule::Len(Padding(Left))),
        ("ps", Rule::Len(Padding(Left))),
        ("pe", Rule::Len(Padding(Right))),
        ("m", Rule::Len(Margin(All))),
        ("mx", Rule::Len(Margin(Side::X))),
        ("my", Rule::Len(Margin(Side::Y))),
        ("mt", Rule::Len(Margin(Top))),
        ("mr", Rule::Len(Margin(Right))),
        ("mb", Rule::Len(Margin(Bottom))),
        ("ml", Rule::Len(Margin(Left))),
        ("ms", Rule::Len(Margin(Left))),
        ("me", Rule::Len(Margin(Right))),
        ("inset", Rule::Len(Inset(All))),
        ("inset-x", Rule::Len(Inset(Side::X))),
        ("inset-y", Rule::Len(Inset(Side::Y))),
        ("top", Rule::Len(Inset(Top))),
        ("right", Rule::Len(Inset(Right))),
        ("bottom", Rule::Len(Inset(Bottom))),
        ("left", Rule::Len(Inset(Left))),
        ("start", Rule::Len(Inset(Left))),
        ("end", Rule::Len(Inset(Right))),
        ("gap", Rule::Len(Gap(Both))),
        ("gap-x", Rule::Len(Gap(X))),
        ("gap-y", Rule::Len(Gap(Y))),
        ("w", Rule::Len(Size(X))),
        ("h", Rule::Len(Size(Y))),
        ("size", Rule::Len(Size(Both))),
        ("min-w", Rule::Len(MinSize(X))),
        ("min-h", Rule::Len(MinSize(Y))),
        ("max-w", Rule::Len(MaxSize(X))),
        ("max-h", Rule::Len(MaxSize(Y))),
        ("basis", Rule::Len(Basis)),
        ("translate", Rule::Len(Translate(Both))),
        ("translate-x", Rule::Len(Translate(X))),
        ("translate-y", Rule::Len(Translate(Y))),
        ("translate-z", Rule::Len(TranslateZ)),
        ("rounded", Rule::Len(Radius(Corners::All))),
        ("rounded-t", Rule::Len(Radius(Corners::Top))),
        ("rounded-r", Rule::Len(Radius(Corners::Right))),
        ("rounded-b", Rule::Len(Radius(Corners::Bottom))),
        ("rounded-l", Rule::Len(Radius(Corners::Left))),
        ("rounded-tl", Rule::Len(Radius(Corners::TopLeft))),
        ("rounded-tr", Rule::Len(Radius(Corners::TopRight))),
        ("rounded-br", Rule::Len(Radius(Corners::BottomRight))),
        ("rounded-bl", Rule::Len(Radius(Corners::BottomLeft))),
        // Logical corners, left to right.
        ("rounded-s", Rule::Len(Radius(Corners::Left))),
        ("rounded-e", Rule::Len(Radius(Corners::Right))),
        ("rounded-ss", Rule::Len(Radius(Corners::TopLeft))),
        ("rounded-se", Rule::Len(Radius(Corners::TopRight))),
        ("rounded-ee", Rule::Len(Radius(Corners::BottomRight))),
        ("rounded-es", Rule::Len(Radius(Corners::BottomLeft))),
        ("border", Rule::Border(All)),
        ("border-x", Rule::Border(Side::X)),
        ("border-y", Rule::Border(Side::Y)),
        ("border-t", Rule::Border(Top)),
        ("border-r", Rule::Border(Right)),
        ("border-b", Rule::Border(Bottom)),
        ("border-l", Rule::Border(Left)),
        ("opacity", Rule::Num(Opacity)),
        ("rotate", Rule::Num(Rotate)),
        ("rotate-x", Rule::Num(RotateX)),
        ("rotate-y", Rule::Num(RotateY)),
        ("rotate-z", Rule::Num(RotateZ)),
        ("perspective", Rule::Perspective),
        ("perspective-origin", Rule::PerspectiveOrigin),
        ("scale", Rule::Num(Scale(Both))),
        ("scale-x", Rule::Num(Scale(X))),
        ("scale-y", Rule::Num(Scale(Y))),
        ("grow", Rule::Num(Grow)),
        ("flex-grow", Rule::Num(Grow)),
        ("shrink", Rule::Num(Shrink)),
        ("flex-shrink", Rule::Num(Shrink)),
        ("text", Rule::Text),
        ("font", Rule::Font),
        ("font-features", Rule::FontFeatures),
        ("bg", Rule::Bg),
        ("bg-linear", Rule::Linear { legacy: false }),
        ("bg-gradient", Rule::Linear { legacy: true }),
        ("bg-radial", Rule::Radial),
        ("from", Rule::Stop(0)),
        ("via", Rule::Stop(1)),
        ("to", Rule::Stop(2)),
        ("shadow", Rule::Shadow),
        ("leading", Rule::Leading),
        ("tracking", Rule::Tracking),
        ("origin", Rule::Origin),
        ("object", Rule::ObjectPosition),
        ("grid-cols", Rule::GridCols),
        ("grid-rows", Rule::GridRows),
        ("col-span", Rule::ColSpan),
        ("row-span", Rule::RowSpan),
        ("line-clamp", Rule::LineClamp),
        ("aspect", Rule::Aspect),
        ("backdrop-blur", Rule::BackdropBlur),
        ("blur", Rule::Blur),
        ("brightness", Rule::Num(Brightness)),
        ("contrast", Rule::Num(Contrast)),
        ("grayscale", Rule::Num(Grayscale)),
        ("saturate", Rule::Num(Saturate)),
        ("text-shadow", Rule::TextShadow),
        ("z", Rule::ZIndex),
    ]
};

/// Whole classes with no value.
#[rustfmt::skip]
const STATICS: &[(&str, fn(&mut Parsed))] = &[
    ("flex", |p| display(p, Display::Flex, false)),
    ("inline-flex", |p| display(p, Display::Flex, true)),
    ("grid", |p| display(p, Display::Grid, false)),
    ("inline-grid", |p| display(p, Display::Grid, true)),
    ("block", |p| display(p, Display::Block, false)),
    ("inline-block", |p| display(p, Display::Block, true)),
    ("hidden", |p| display(p, Display::None, false)),
    ("visible", |p| p.refinement.visibility = Some(Visibility::Visible)),
    ("invisible", |p| p.refinement.visibility = Some(Visibility::Hidden)),
    ("flex-row", |p| p.refinement.flex_direction = Some(FlexDirection::Row)),
    ("flex-row-reverse", |p| p.refinement.flex_direction = Some(FlexDirection::RowReverse)),
    ("flex-col", |p| p.refinement.flex_direction = Some(FlexDirection::Column)),
    ("flex-col-reverse", |p| p.refinement.flex_direction = Some(FlexDirection::ColumnReverse)),
    ("flex-wrap", |p| p.refinement.flex_wrap = Some(FlexWrap::Wrap)),
    ("flex-wrap-reverse", |p| p.refinement.flex_wrap = Some(FlexWrap::WrapReverse)),
    ("flex-nowrap", |p| p.refinement.flex_wrap = Some(FlexWrap::NoWrap)),
    ("flex-1", |p| flex(p, 1., 1., gpui::relative(0.).into())),
    ("flex-auto", |p| flex(p, 1., 1., gpui::Length::Auto)),
    ("flex-initial", |p| flex(p, 0., 1., gpui::Length::Auto)),
    ("flex-none", |p| flex(p, 0., 0., gpui::Length::Auto)),
    ("items-start", |p| p.refinement.align_items = Some(AlignItems::FlexStart)),
    ("items-end", |p| p.refinement.align_items = Some(AlignItems::FlexEnd)),
    ("items-center", |p| p.refinement.align_items = Some(AlignItems::Center)),
    ("items-baseline", |p| p.refinement.align_items = Some(AlignItems::Baseline)),
    ("items-stretch", |p| p.refinement.align_items = Some(AlignItems::Stretch)),
    ("self-start", |p| p.refinement.align_self = Some(AlignItems::FlexStart)),
    ("self-end", |p| p.refinement.align_self = Some(AlignItems::FlexEnd)),
    ("self-center", |p| p.refinement.align_self = Some(AlignItems::Center)),
    ("self-baseline", |p| p.refinement.align_self = Some(AlignItems::Baseline)),
    ("self-stretch", |p| p.refinement.align_self = Some(AlignItems::Stretch)),
    ("justify-start", |p| p.refinement.justify_content = Some(AlignContent::FlexStart)),
    ("justify-end", |p| p.refinement.justify_content = Some(AlignContent::FlexEnd)),
    ("justify-center", |p| p.refinement.justify_content = Some(AlignContent::Center)),
    ("justify-between", |p| p.refinement.justify_content = Some(AlignContent::SpaceBetween)),
    ("justify-around", |p| p.refinement.justify_content = Some(AlignContent::SpaceAround)),
    ("justify-evenly", |p| p.refinement.justify_content = Some(AlignContent::SpaceEvenly)),
    ("justify-stretch", |p| p.refinement.justify_content = Some(AlignContent::Stretch)),
    ("content-start", |p| p.refinement.align_content = Some(AlignContent::FlexStart)),
    ("content-end", |p| p.refinement.align_content = Some(AlignContent::FlexEnd)),
    ("content-center", |p| p.refinement.align_content = Some(AlignContent::Center)),
    ("content-between", |p| p.refinement.align_content = Some(AlignContent::SpaceBetween)),
    ("content-around", |p| p.refinement.align_content = Some(AlignContent::SpaceAround)),
    ("content-evenly", |p| p.refinement.align_content = Some(AlignContent::SpaceEvenly)),
    ("content-stretch", |p| p.refinement.align_content = Some(AlignContent::Stretch)),
    ("relative", |p| p.refinement.position = Some(Position::Relative)),
    ("absolute", |p| p.refinement.position = Some(Position::Absolute)),
    ("overflow-hidden", |p| overflow(p, Both, Overflow::Hidden)),
    ("overflow-clip", |p| overflow(p, Both, Overflow::Clip)),
    ("overflow-visible", |p| overflow(p, Both, Overflow::Visible)),
    ("overflow-x-hidden", |p| overflow(p, X, Overflow::Hidden)),
    ("overflow-y-hidden", |p| overflow(p, Y, Overflow::Hidden)),
    ("overflow-x-clip", |p| overflow(p, X, Overflow::Clip)),
    ("overflow-y-clip", |p| overflow(p, Y, Overflow::Clip)),
    ("overflow-x-visible", |p| overflow(p, X, Overflow::Visible)),
    ("overflow-y-visible", |p| overflow(p, Y, Overflow::Visible)),
    ("border-solid", |p| p.refinement.border_style = Some(BorderStyle::Solid)),
    ("border-dashed", |p| p.refinement.border_style = Some(BorderStyle::Dashed)),
    ("italic", |p| p.refinement.text.font_style = Some(FontStyle::Italic)),
    ("not-italic", |p| p.refinement.text.font_style = Some(FontStyle::Normal)),
    ("underline", |p| p.refinement.text.underline = Some(UnderlineStyle { thickness: px(1.), ..Default::default() })),
    ("line-through", |p| p.refinement.text.strikethrough = Some(StrikethroughStyle { thickness: px(1.), ..Default::default() })),
    ("uppercase", |p| p.text_transform = Some(TextTransform::Uppercase)),
    ("lowercase", |p| p.text_transform = Some(TextTransform::Lowercase)),
    ("capitalize", |p| p.text_transform = Some(TextTransform::Capitalize)),
    ("normal-case", |p| p.text_transform = Some(TextTransform::None)),
    ("tabular-nums", |p| numbers(p, Some(*b"tnum"))),
    ("proportional-nums", |p| numbers(p, Some(*b"pnum"))),
    ("normal-nums", |p| numbers(p, None)),
    ("whitespace-nowrap", |p| white_space(p, WhiteSpace::Nowrap, WhiteSpaceCollapse::Collapse)),
    ("text-nowrap", |p| p.refinement.text.white_space = Some(WhiteSpace::Nowrap)),
    ("whitespace-normal", |p| white_space(p, WhiteSpace::Normal, WhiteSpaceCollapse::Collapse)),
    ("whitespace-pre-line", |p| white_space(p, WhiteSpace::Normal, WhiteSpaceCollapse::PreserveBreaks)),
    ("whitespace-pre-wrap", |p| white_space(p, WhiteSpace::Normal, WhiteSpaceCollapse::Preserve)),
    ("text-wrap", |p| p.refinement.text.white_space = Some(WhiteSpace::Normal)),
    ("text-balance", |p| p.refinement.text.white_space = Some(WhiteSpace::Balance)),
    ("text-ellipsis", |p| p.refinement.text.text_overflow = Some(TextOverflow::Truncate("…".into()))),
    ("truncate", |p| {
        overflow(p, Both, Overflow::Hidden);
        white_space(p, WhiteSpace::Nowrap, WhiteSpaceCollapse::Collapse);
        p.refinement.text.text_overflow = Some(TextOverflow::Truncate("…".into()));
    }),
    ("object-cover", |p| p.object_fit = Some(ObjectFit::Cover)),
    ("object-contain", |p| p.object_fit = Some(ObjectFit::Contain)),
    ("object-fill", |p| p.object_fit = Some(ObjectFit::Fill)),
    ("object-none", |p| p.object_fit = Some(ObjectFit::None)),
    ("object-scale-down", |p| p.object_fit = Some(ObjectFit::ScaleDown)),
    ("transform-3d", |p| p.transform.preserve_3d = true),
    ("transform-flat", |p| p.transform.preserve_3d = false),
    ("backface-hidden", |p| p.transform.backface_hidden = true),
    ("backface-visible", |p| p.transform.backface_hidden = false),
    ("mix-blend-normal", |p| p.refinement.blend_mode = Some(BlendMode::Normal)),
    ("mix-blend-screen", |p| p.refinement.blend_mode = Some(BlendMode::Screen)),
    ("mix-blend-multiply", |p| p.refinement.blend_mode = Some(BlendMode::Multiply)),
    ("overlap-ok", |p| p.overlap_ok = true),
];

/// CSS `white-space`: wrapping (GPUI) and collapsing (the bridge) together. Like CSS, it
/// leaves `text-balance` in place when it wraps.
fn white_space(p: &mut Parsed, wrap: WhiteSpace, collapse: WhiteSpaceCollapse) {
    if !(wrap == WhiteSpace::Normal && p.refinement.text.white_space == Some(WhiteSpace::Balance)) {
        p.refinement.text.white_space = Some(wrap);
    }
    p.white_space_collapse = Some(collapse);
}

/// Digit spacing as an OpenType feature; `None` is the font's default. A font without the
/// feature ignores it (the bundled IBM Plex and Lilex digits are tabular already).
fn numbers(p: &mut Parsed, feature: Option<[u8; 4]>) {
    let add = feature.map(|tag| (FontFeatureTag::expect_valid(tag), 1));
    features(p, &[*b"tnum", *b"pnum"], add.into_iter().collect());
}

/// Sets `add` over the features other classes set (so `tabular-nums` and `font-features-*`
/// combine, like CSS's `font-variant-numeric` and `font-feature-settings`), without `drop`.
fn features(p: &mut Parsed, drop: &[[u8; 4]], add: Vec<(FontFeatureTag, u32)>) {
    let set = p.refinement.text.font_features.take().unwrap_or_default();
    let mut list: Vec<_> = (set.tag_value_list().iter().copied())
        .filter(|(tag, _)| {
            !drop.contains(&tag.to_bytes()) && !add.iter().any(|(added, _)| added == tag)
        })
        .collect();
    list.extend(add);
    p.refinement.text.font_features = Some(FontFeatures::new(list));
}

/// CSS `font-feature-settings`: `normal`, or comma-separated `'tag'`s, each optionally followed
/// by `on`, `off` or a number.
fn feature_settings(css: &str) -> Option<Vec<(FontFeatureTag, u32)>> {
    if css.trim() == "normal" {
        return Some(Vec::new());
    }
    (css.split(','))
        .map(|item| {
            let (tag, value) = match item.split_whitespace().collect::<Vec<_>>()[..] {
                [tag] | [tag, "on"] => (tag, 1),
                [tag, "off"] => (tag, 0),
                [tag, value] => (tag, value.parse().ok()?),
                _ => return None,
            };
            Some((tag.trim_matches(['\'', '"']).parse().ok()?, value))
        })
        .collect()
}

fn flex(p: &mut Parsed, grow: f32, shrink: f32, basis: gpui::Length) {
    p.refinement.flex_grow = Some(grow);
    p.refinement.flex_shrink = Some(shrink);
    p.refinement.flex_basis = Some(basis);
}

fn display(p: &mut Parsed, display: Display, inline: bool) {
    p.refinement.display = Some(display);
    p.inline = inline;
}

fn overflow(p: &mut Parsed, axis: Axis, value: Overflow) {
    let [x, y] = axis.axes();
    if x {
        p.refinement.overflow.x = Some(value);
    }
    if y {
        p.refinement.overflow.y = Some(value);
    }
}

const ANIMATE: &str = "CSS transitions and animations don't run in video; animate with t \
                       (interpolate, spring)";
const FILTERS: &str = "only blur-*, brightness-*, contrast-*, grayscale, saturate-* and \
                       backdrop-blur-* filters are supported";
const INTERACTIVE: &str = "interaction classes have no meaning in video";
const SCROLL: &str = "scrolling has no meaning in video; use overflow-hidden";
const OPACITY_V3: &str = "v3 opacity utilities are gone; use a modifier like bg-black/50";

/// Known-unsupported class prefixes, with what to do instead.
const UNSUPPORTED: &[(&str, &str)] = &[
    ("space-x-", "space-x isn't supported; use flex with gap-x-*"),
    (
        "space-y-",
        "space-y isn't supported; use flex flex-col with gap-y-*",
    ),
    (
        "divide-",
        "divide isn't supported; put border-* on the children",
    ),
    (
        "bg-conic",
        "conic gradients aren't supported; use bg-linear-* or bg-radial-*",
    ),
    (
        "bg-[url",
        "background images aren't supported; use an absolute <img> with object-cover",
    ),
    ("bg-opacity-", OPACITY_V3),
    ("text-opacity-", OPACITY_V3),
    ("border-opacity-", OPACITY_V3),
    ("transition", ANIMATE),
    ("duration-", ANIMATE),
    ("ease-", ANIMATE),
    ("delay-", ANIMATE),
    ("animate-", ANIMATE),
    ("backdrop-brightness", FILTERS),
    ("backdrop-contrast", FILTERS),
    ("backdrop-grayscale", FILTERS),
    ("backdrop-hue-rotate", FILTERS),
    ("backdrop-invert", FILTERS),
    ("backdrop-opacity", FILTERS),
    ("backdrop-saturate", FILTERS),
    ("backdrop-sepia", FILTERS),
    ("backdrop-filter", FILTERS),
    ("drop-shadow", FILTERS),
    ("hue-rotate-", FILTERS),
    ("invert", FILTERS),
    ("sepia", FILTERS),
    (
        "mix-blend-",
        "only mix-blend-normal, mix-blend-screen and mix-blend-multiply are supported",
    ),
    (
        "bg-blend-",
        "background blend modes aren't supported; use mix-blend-* on an element",
    ),
    ("ring", "rings aren't supported; use border-* or shadow-*"),
    ("outline", "outlines aren't supported; use border-*"),
    ("cursor-", INTERACTIVE),
    ("pointer-events-", INTERACTIVE),
    ("select-", INTERACTIVE),
    ("overflow-auto", SCROLL),
    ("overflow-scroll", SCROLL),
    ("overflow-x-", SCROLL),
    ("overflow-y-", SCROLL),
    (
        "fixed",
        "fixed isn't supported; use absolute (the video frame is the viewport)",
    ),
    ("sticky", "sticky has no meaning in video; use absolute"),
    (
        "static",
        "static isn't supported; elements are relative by default",
    ),
    (
        "inline",
        "inline layout isn't supported; use flex, or <span>s inside a text block",
    ),
    ("float-", "floats aren't supported; use flex"),
    ("columns-", "columns aren't supported; use grid grid-cols-*"),
    ("text-justify", "justified text isn't supported"),
    (
        "text-pretty",
        "text-pretty isn't supported; break lines explicitly",
    ),
    (
        "decoration-",
        "decoration styles aren't supported; underline uses the text color",
    ),
    ("skew-", "skew isn't supported; use rotate-* and scale-*"),
    (
        "scale-z-",
        "scale-z isn't supported; scale the children's translate-z instead",
    ),
];

fn resolve(token: &str) -> Result<Class<'_>, String> {
    if has_variant(token) {
        return Err(
            "variants (hover:, md:, dark:, …) don't apply in video; write the final style, \
             or animate with t"
                .into(),
        );
    }
    if let Some(value) = (token.strip_prefix("[font-feature-settings:"))
        .and_then(|v| v.strip_suffix(']'))
    {
        let rule = Rule::FontFeatures;
        return Ok(Class::Rule { rule, value, negative: false });
    }
    if let Some((_, apply)) = STATICS.iter().find(|(name, _)| *name == token) {
        let rank = match token {
            "flex-1" | "flex-auto" | "flex-initial" | "flex-none" | "truncate" => 3,
            "overflow-hidden" | "overflow-clip" | "overflow-visible" => 2,
            _ => 1,
        };
        return Ok(Class::Static {
            apply: *apply,
            rank,
        });
    }
    let (negative, body) = match token.strip_prefix('-') {
        Some(body) => (true, body),
        None => (false, token),
    };
    if let Some((_, message)) = UNSUPPORTED
        .iter()
        .find(|(prefix, _)| body.starts_with(prefix))
    {
        return Err((*message).into());
    }
    let Some((prefix, rule, value)) = RULES
        .iter()
        .filter_map(|(prefix, rule)| match body.strip_prefix(prefix) {
            Some("") => Some((*prefix, *rule, "")),
            Some(rest) => rest.strip_prefix('-').map(|value| (*prefix, *rule, value)),
            None => None,
        })
        .max_by_key(|(prefix, ..)| prefix.len())
    else {
        let hint = suggest(token, STATICS.iter().map(|(name, _)| *name));
        return Err(match hint {
            Some(hint) => format!("unknown class; did you mean {hint}?"),
            None => "unknown class".into(),
        });
    };
    if value.starts_with('-') {
        return Err("double dash: put the minus first, e.g. -m-4".into());
    }
    if negative && !rule.allows_negative() {
        return Err(format!("{prefix}-* can't be negative"));
    }
    if value.starts_with('(') || value.contains("var(") {
        return Err(
            "CSS variables aren't supported; compute the value in JS and pass it \
                    through style"
                .into(),
        );
    }
    Ok(Class::Rule {
        rule,
        value,
        negative,
    })
}

/// `hover:bg-red-500`, ignoring colons inside arbitrary values.
fn has_variant(token: &str) -> bool {
    let mut depth = 0i32;
    token.chars().any(|c| {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth -= 1,
            _ => {}
        }
        c == ':' && depth == 0
    })
}

/// rem
const CONTAINERS: &[(&str, f32)] = &[
    ("3xs", 16.),
    ("2xs", 18.),
    ("xs", 20.),
    ("sm", 24.),
    ("md", 28.),
    ("lg", 32.),
    ("xl", 36.),
    ("2xl", 42.),
    ("3xl", 48.),
    ("4xl", 56.),
    ("5xl", 64.),
    ("6xl", 72.),
    ("7xl", 80.),
];

/// rem; "" is bare `rounded`.
const RADII: &[(&str, f32)] = &[
    ("none", 0.),
    ("xs", 0.125),
    ("sm", 0.25),
    ("", 0.25),
    ("md", 0.375),
    ("lg", 0.5),
    ("xl", 0.75),
    ("2xl", 1.),
    ("3xl", 1.5),
    ("4xl", 2.),
    ("full", 624.9375), // 9999px / 16
];

/// (name, rem, line height as a multiple of the font size)
const TEXT_SIZES: &[(&str, f32, f32)] = &[
    ("xs", 0.75, 1. / 0.75),
    ("sm", 0.875, 1.25 / 0.875),
    ("base", 1., 1.5),
    ("lg", 1.125, 1.75 / 1.125),
    ("xl", 1.25, 1.75 / 1.25),
    ("2xl", 1.5, 2. / 1.5),
    ("3xl", 1.875, 2.25 / 1.875),
    ("4xl", 2.25, 2.5 / 2.25),
    ("5xl", 3., 1.),
    ("6xl", 3.75, 1.),
    ("7xl", 4.5, 1.),
    ("8xl", 6., 1.),
    ("9xl", 8., 1.),
];

const WEIGHTS: &[(&str, f32)] = &[
    ("thin", 100.),
    ("extralight", 200.),
    ("light", 300.),
    ("normal", 400.),
    ("medium", 500.),
    ("semibold", 600.),
    ("bold", 700.),
    ("extrabold", 800.),
    ("black", 900.),
];

/// Generic family names; the font loader maps them to the bundled defaults.
const FAMILIES: &[(&str, &str)] = &[
    ("sans", "sans-serif"),
    ("serif", "serif"),
    ("mono", "monospace"),
];

const LEADING: &[(&str, f32)] = &[
    ("none", 1.),
    ("tight", 1.25),
    ("snug", 1.375),
    ("normal", 1.5),
    ("relaxed", 1.625),
    ("loose", 2.),
];

/// em
const TRACKING: &[(&str, f32)] = &[
    ("tighter", -0.05),
    ("tight", -0.025),
    ("normal", 0.),
    ("wide", 0.025),
    ("wider", 0.05),
    ("widest", 0.1),
];

/// (x, y, blur, spread, black alpha) per layer; "" is bare `shadow`.
type Layer = [f32; 5];
const SHADOWS: &[(&str, &[Layer])] = &[
    ("none", &[]),
    ("2xs", &[[0., 1., 0., 0., 0.05]]),
    ("xs", &[[0., 1., 2., 0., 0.05]]),
    ("sm", &[[0., 1., 3., 0., 0.1], [0., 1., 2., -1., 0.1]]),
    ("", &[[0., 1., 3., 0., 0.1], [0., 1., 2., -1., 0.1]]),
    ("md", &[[0., 4., 6., -1., 0.1], [0., 2., 4., -2., 0.1]]),
    ("lg", &[[0., 10., 15., -3., 0.1], [0., 4., 6., -4., 0.1]]),
    ("xl", &[[0., 20., 25., -5., 0.1], [0., 8., 10., -6., 0.1]]),
    ("2xl", &[[0., 25., 50., -12., 0.25]]),
];

/// `blur-*` and `backdrop-blur-*`, px: the Gaussian's standard deviation, as in CSS `blur()`.
/// "" is bare `blur`, which Tailwind v4 keeps as `blur-sm`.
const BLURS: &[(&str, f32)] = &[
    ("none", 0.),
    ("xs", 4.),
    ("sm", 8.),
    ("", 8.),
    ("md", 12.),
    ("lg", 16.),
    ("xl", 24.),
    ("2xl", 40.),
    ("3xl", 64.),
];

/// One `grid-template-*` track: `320px`, `2rem`, `25%`, `1fr` or `auto`.
fn grid_track(s: &str) -> Option<GridTrack> {
    if let Some(flex) = s.strip_suffix("fr") {
        return num(flex).filter(|f| *f >= 0.).map(GridTrack::Fr);
    }
    match css_len(s)? {
        Len::Px(v) if v >= 0. => Some(GridTrack::Length(px(v).into())),
        Len::Frac(v) if v >= 0. => Some(GridTrack::Length(gpui::relative(v))),
        Len::Auto => Some(GridTrack::Auto),
        _ => None,
    }
}

fn blur_radius(v: &str) -> Result<f32, String> {
    lookup(BLURS, v)
        .or_else(|| match arbitrary(v).and_then(|a| css_len(&a)) {
            Some(Len::Px(px)) if px >= 0. => Some(px),
            _ => None,
        })
        .ok_or_else(|| "expected none, xs, sm, md, lg, xl, 2xl, 3xl or [10px]".into())
}

/// Tailwind v4.1 `text-shadow-*`: (x, y, blur, black alpha) per layer.
const TEXT_SHADOWS: &[(&str, &[[f32; 4]])] = &[
    ("none", &[]),
    ("2xs", &[[0., 1., 0., 0.15]]),
    ("xs", &[[0., 1., 1., 0.2]]),
    (
        "sm",
        &[
            [0., 1., 0., 0.075],
            [0., 1., 1., 0.075],
            [0., 2., 2., 0.075],
        ],
    ),
    (
        "md",
        &[[0., 1., 1., 0.1], [0., 1., 2., 0.1], [0., 2., 4., 0.1]],
    ),
    (
        "lg",
        &[[0., 1., 2., 0.1], [0., 3., 2., 0.1], [0., 4., 8., 0.1]],
    ),
];

/// `bg-linear-to-*` directions.
const DIRECTIONS: &[(&str, GradientDirection)] = &[
    ("t", GradientDirection::Angle(0.)),
    ("tr", GradientDirection::Corner(Corner::TopRight)),
    ("r", GradientDirection::Angle(90.)),
    ("br", GradientDirection::Corner(Corner::BottomRight)),
    ("b", GradientDirection::Angle(180.)),
    ("bl", GradientDirection::Corner(Corner::BottomLeft)),
    ("l", GradientDirection::Angle(270.)),
    ("tl", GradientDirection::Corner(Corner::TopLeft)),
];

/// `perspective-*`, px.
const PERSPECTIVES: &[(&str, f32)] = &[
    ("dramatic", 100.),
    ("near", 300.),
    ("normal", 500.),
    ("midrange", 800.),
    ("distant", 1200.),
];

/// (x, y) as fractions of the box.
const ORIGINS: &[(&str, [f32; 2])] = &[
    ("center", [0.5, 0.5]),
    ("top", [0.5, 0.]),
    ("top-right", [1., 0.]),
    ("right", [1., 0.5]),
    ("bottom-right", [1., 1.]),
    ("bottom", [0.5, 1.]),
    ("bottom-left", [0., 1.]),
    ("left", [0., 0.5]),
    ("top-left", [0., 0.]),
];

fn lookup<T: Copy>(table: &[(&str, T)], key: &str) -> Option<T> {
    table.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// `[...]` contents, with underscores as spaces.
fn arbitrary(v: &str) -> Option<String> {
    v.strip_prefix('[')?
        .strip_suffix(']')
        .map(|s| s.replace('_', " "))
}

fn fraction(v: &str) -> Option<f32> {
    let (a, b) = v.split_once('/')?;
    let (a, b) = (num(a)?, num(b)?);
    (b != 0.).then(|| a / b)
}

/// The spacing scale (4 = 16px), fractions, `full`, `auto`, `px`, `screen`, `[123px]`.
fn spacing(v: &str) -> Option<Len> {
    match v {
        "px" => Some(Len::Px(1.)),
        "full" => Some(Len::Frac(1.)),
        "auto" => Some(Len::Auto),
        "screen" | "dvw" | "dvh" | "svw" | "svh" | "lvw" | "lvh" => Some(Len::Frac(1.)),
        _ => arbitrary(v)
            .and_then(|a| css_len(&a))
            .or_else(|| fraction(v).map(Len::Frac))
            .or_else(|| num(v).map(|n| Len::Px(n * 4.))),
    }
}

const SPACING_HINT: &str =
    "expected a spacing number (4 = 16px), a fraction (1/2), full, auto, px, or [123px]";

/// Tailwind's `leading-*` and `text-*/N` line heights.
fn leading(v: &str) -> Option<Len> {
    if let Some(ratio) = lookup(LEADING, v) {
        return Some(Len::Frac(ratio));
    }
    match arbitrary(v) {
        // Unitless arbitrary line heights are multiples of the font size, as in CSS.
        Some(a) => num(&a).map(Len::Frac).or_else(|| css_len(&a)),
        None => num(v).map(|n| Len::Px(n * 4.)),
    }
}

#[derive(Default)]
struct State {
    out: Parsed,
    /// From `leading-*` or `text-*/N`; beats a text size's default line height.
    leading: Option<Len>,
    size_leading: Option<f32>,
    /// The color space is `None` when it depends on the stops (an arbitrary angle).
    gradient: Option<(GradientShape, Option<ColorSpace>)>,
    /// `from-*`, `via-*`, `to-*`.
    stops: [Stop; 3],
    /// Stops listed in `bg-linear-[…]`, `bg-radial-[…]` or `bg-[linear-gradient(…)]`.
    listed_stops: Option<Vec<Stop>>,
    stop_token: Option<String>,
    shadow: Option<Vec<BoxShadow>>,
    shadow_alpha: Option<f32>,
    shadow_color: Option<(Hsla, String)>,
    text_shadow: Option<Vec<TextShadow>>,
    text_shadow_alpha: Option<f32>,
    text_shadow_color: Option<(Hsla, String)>,
}

#[derive(Default, Clone, Copy)]
struct Stop {
    color: Option<Hsla>,
    /// Hex, rgb() or hsl(): see `is_legacy`.
    legacy: bool,
    position: Option<f32>,
}

impl State {
    fn diagnose(&mut self, input: &str, message: String) {
        self.out.diagnostics.push(Diagnostic {
            input: input.into(),
            message,
        });
    }

    fn apply(&mut self, rule: Rule, v: &str, negative: bool) -> Result<(), String> {
        let sign = if negative { -1. } else { 1. };
        match rule {
            Rule::Len(prop) => {
                let len = match prop {
                    LenProp::Radius(_) => lookup(RADII, v)
                        .map(|rem| Len::Px(rem * 16.))
                        .or_else(|| arbitrary(v).and_then(|a| css_len(&a)))
                        .ok_or("expected sm, md, lg, xl, 2xl, 3xl, full, none or [12px]")?,
                    LenProp::MaxSize(_) if v == "none" => Len::Auto,
                    LenProp::Size(_)
                    | LenProp::MinSize(_)
                    | LenProp::MaxSize(_)
                    | LenProp::Basis => lookup(CONTAINERS, v)
                        .map(|rem| Len::Px(rem * 16.))
                        .or_else(|| spacing(v))
                        .ok_or(SPACING_HINT)?,
                    _ => spacing(v).ok_or(SPACING_HINT)?,
                };
                self.out.set_len(prop, if negative { -len } else { len })
            }
            Rule::Num(prop) => {
                let n = match (prop, arbitrary(v)) {
                    (NumProp::Grow | NumProp::Shrink | NumProp::Grayscale, _) if v.is_empty() => {
                        Some(1.)
                    }
                    (
                        NumProp::Rotate | NumProp::RotateX | NumProp::RotateY | NumProp::RotateZ,
                        Some(a),
                    ) => angle(&a),
                    (
                        NumProp::Rotate | NumProp::RotateX | NumProp::RotateY | NumProp::RotateZ,
                        None,
                    ) => num(v),
                    (_, Some(a)) => ratio(&a),
                    (NumProp::Grow | NumProp::Shrink, None) => num(v),
                    // opacity-50, scale-110
                    (_, None) => num(v).map(|n| n / 100.),
                }
                .ok_or_else(|| format!("can't parse '{v}' as a number"))?;
                self.out.set_num(prop, n * sign);
                Ok(())
            }
            Rule::Border(side) => {
                let width = match v {
                    "" => Some(Len::Px(1.)),
                    _ => num(v).map(Len::Px).or_else(|| {
                        arbitrary(v)
                            .filter(|a| css_color(a).is_none())
                            .and_then(|a| css_len(&a))
                    }),
                };
                if let Some(width) = width {
                    return self.out.set_len(LenProp::BorderWidth(side), width);
                }
                let color = class_color(v)?;
                if !matches!(side, Side::All) {
                    return Err(
                        "per-side border colors aren't supported (GPUI has one border \
                                color); use border-<color>"
                            .into(),
                    );
                }
                self.out.set_color(ColorProp::Border, color);
                Ok(())
            }
            Rule::ZIndex => {
                let z: i32 = (arbitrary(v).as_deref().unwrap_or(v).parse())
                    .map_err(|_| "expected a whole number, like z-10, -z-10 or z-[5]")?;
                self.out.z_index = if negative { z.saturating_neg() } else { z };
                Ok(())
            }
            Rule::Text => self.text(v),
            Rule::Font => {
                if let Some(weight) = lookup(WEIGHTS, v) {
                    self.out.set_num(NumProp::FontWeight, weight);
                    return Ok(());
                }
                let family = match (lookup(FAMILIES, v), arbitrary(v)) {
                    (Some(family), _) => family.to_string(),
                    (None, Some(a)) => {
                        let weight = match a.as_str() {
                            "normal" => Some(400.),
                            "bold" => Some(700.),
                            "bolder" | "lighter" | "inherit" | "initial" | "unset" => {
                                return Err(format!(
                                    "'{a}' is ambiguous here; use a weight \
                                                    like font-bold or font-[600]"
                                ));
                            }
                            k if lookup(WEIGHTS, k).is_some() => {
                                return Err(format!(
                                    "use font-{k} for a weight; quote a \
                                                    family named '{k}' as font-['{k}']"
                                ));
                            }
                            a => num(a),
                        };
                        if let Some(weight) = weight {
                            self.out.set_num(NumProp::FontWeight, weight);
                            return Ok(());
                        }
                        a.trim_matches(|c| c == '\'' || c == '"').to_string()
                    }
                    (None, None) => {
                        return Err("expected a weight (thin…black), sans, serif, mono, or \
                                    font-[Family_Name]"
                            .into());
                    }
                };
                self.out.refinement.text.font_family = Some(family.into());
                Ok(())
            }
            Rule::Bg => {
                let css = arbitrary(v).unwrap_or_default();
                for (function, radial) in [("linear-gradient(", false), ("radial-gradient(", true)]
                {
                    if let Some(args) = css.strip_prefix(function).and_then(|a| a.strip_suffix(')'))
                    {
                        let (shape, stops) = gradient_args(args, radial)?;
                        self.listed_stops = stops;
                        self.gradient = Some((shape, None));
                        return Ok(());
                    }
                }
                self.out.set_color(ColorProp::Background, class_color(v)?);
                Ok(())
            }
            Rule::Radial => {
                let (base, modifier) = split_modifier(v);
                // Tailwind writes `in oklab` for the bare class; an arbitrary position leaves the
                // color space to CSS.
                let (shape, space) = match arbitrary(base) {
                    Some(a) => {
                        let (shape, stops) = gradient_args(&a, true)?;
                        self.listed_stops = stops;
                        (shape, None)
                    }
                    None if base.is_empty() => (
                        GradientShape::Radial { center: [0.5; 2] },
                        Some(ColorSpace::Oklab),
                    ),
                    None => return Err("expected bg-radial or bg-radial-[at_25%_75%]".into()),
                };
                self.gradient = Some((shape, interpolation(modifier)?.or(space)));
                Ok(())
            }
            Rule::Linear { legacy } => {
                let (base, modifier) = split_modifier(v);
                let explicit = interpolation(modifier)?;
                // Tailwind writes `in oklab` for named and numeric directions; an arbitrary
                // angle leaves it to CSS, which picks from the stop colors.
                let (direction, space) = match (base.strip_prefix("to-"), arbitrary(base)) {
                    (Some(_), _) if negative => return Err("to-* can't be negative".into()),
                    (Some(dir), _) => (lookup(DIRECTIONS, dir), Some(ColorSpace::Oklab)),
                    _ if legacy => (None, None),
                    (None, Some(a)) => {
                        let (shape, stops) = gradient_args(&a, false)?;
                        self.listed_stops = stops;
                        let GradientShape::Linear(direction) = shape else {
                            unreachable!("linear arguments make a linear gradient")
                        };
                        (Some(direction), None)
                    }
                    (None, None) => (
                        num(base).map(GradientDirection::Angle),
                        Some(ColorSpace::Oklab),
                    ),
                };
                let direction = match direction
                    .ok_or("expected to-t/tr/r/br/b/bl/l/tl, an angle (45) or [135deg]")?
                {
                    GradientDirection::Angle(a) => {
                        GradientDirection::Angle((a * sign).rem_euclid(360.))
                    }
                    corner => corner,
                };
                self.gradient = Some((GradientShape::Linear(direction), explicit.or(space)));
                Ok(())
            }
            Rule::Stop(i) => {
                let stop = &mut self.stops[i];
                let pct = arbitrary(v).unwrap_or_else(|| v.into());
                match pct.trim().strip_suffix('%').and_then(num) {
                    Some(pct) => stop.position = Some(pct / 100.),
                    None => {
                        stop.color = Some(class_color(v)?);
                        stop.legacy = is_legacy(v);
                    }
                }
                let prefix = ["from", "via", "to"][i];
                self.stop_token
                    .get_or_insert_with(|| format!("{prefix}-{v}"));
                Ok(())
            }
            Rule::Shadow => {
                let (base, modifier) = split_modifier(v);
                if let Some(layers) = lookup(SHADOWS, base) {
                    self.shadow = Some(layers.iter().map(|l| preset_shadow(*l)).collect());
                    // v4.1 `shadow-xl/20` replaces each layer's alpha.
                    self.shadow_alpha = modifier.map(modifier_alpha).transpose()?;
                    return Ok(());
                }
                if let Some(shadows) = arbitrary(v).and_then(|a| super::object::box_shadow(&a).ok())
                {
                    self.shadow = Some(shadows);
                    return Ok(());
                }
                self.shadow_color = Some((class_color(v)?, format!("shadow-{v}")));
                Ok(())
            }
            Rule::Leading => {
                self.leading = Some(leading(v).ok_or(
                    "expected none, tight, snug, normal, \
                                                      relaxed, loose, a spacing number or [1.1]",
                )?);
                Ok(())
            }
            Rule::Tracking => {
                let em = lookup(TRACKING, v).map(Len::Em);
                let len = em
                    .or_else(|| arbitrary(v).and_then(|a| css_len(&a)))
                    .ok_or("expected tighter, tight, normal, wide, wider, widest or [0.02em]")?;
                self.out
                    .set_len(LenProp::LetterSpacing, if negative { -len } else { len })
            }
            Rule::Origin => {
                let [x, y] = lookup(ORIGINS, v)
                    .or_else(|| arbitrary(v).and_then(|a| origin_pair(&a)))
                    .ok_or("expected center, top, top-right, …, or [25%_75%]")?;
                self.out.transform.origin_x = x;
                self.out.transform.origin_y = y;
                Ok(())
            }
            Rule::ObjectPosition => {
                // v3's `object-left-top` order is still accepted in v4.
                let keyword = match v {
                    "left-top" => "top-left",
                    "right-top" => "top-right",
                    "left-bottom" => "bottom-left",
                    "right-bottom" => "bottom-right",
                    v => v,
                };
                let position = (lookup(ORIGINS, keyword).map(|xy| xy.map(Offset::Fraction)))
                    .or_else(|| arbitrary(v).and_then(|a| object_position(&a)))
                    .ok_or(
                        "expected cover, contain, fill, none, scale-down, or a position: center, \
                         top, top-left, …, bottom-right, or [30%_20%]",
                    )?;
                self.out.object_position = Some(position);
                Ok(())
            }
            Rule::Perspective => {
                self.out.transform.perspective = match v {
                    "none" => None,
                    _ => Some(
                        lookup(PERSPECTIVES, v)
                            .or_else(|| match arbitrary(v).and_then(|a| css_len(&a)) {
                                Some(Len::Px(px)) if px > 0. => Some(px),
                                _ => None,
                            })
                            .ok_or(
                                "expected dramatic, near, normal, midrange, distant, none or \
                                 [800px]",
                            )?,
                    ),
                };
                Ok(())
            }
            Rule::PerspectiveOrigin => {
                self.out.transform.perspective_origin = lookup(ORIGINS, v)
                    .or_else(|| arbitrary(v).and_then(|a| origin_pair(&a)))
                    .ok_or("expected center, top, top-right, …, or [25%_75%]")?;
                Ok(())
            }
            Rule::GridCols | Rule::GridRows => {
                let template = match arbitrary(v) {
                    Some(list) => GridTemplate::Tracks(
                        list.split_whitespace()
                            .map(grid_track)
                            .collect::<Option<Vec<_>>>()
                            .filter(|tracks| !tracks.is_empty())
                            .ok_or("expected tracks of px, %, fr or auto, like [320px_1fr]")?,
                    ),
                    None => GridTemplate::Repeat {
                        repeat: count(v)?,
                        min_size: GridTemplateMinSize::Zero,
                    },
                };
                match rule {
                    Rule::GridCols => self.out.refinement.grid_cols = Some(template),
                    _ => self.out.refinement.grid_rows = Some(template),
                }
                Ok(())
            }
            Rule::ColSpan | Rule::RowSpan => {
                let span = match v {
                    "full" => GridPlacement::Line(1)..GridPlacement::Line(-1),
                    _ => {
                        let n = count(v)?;
                        GridPlacement::Span(n)..GridPlacement::Span(n)
                    }
                };
                let location = self.out.refinement.grid_location_mut();
                match rule {
                    Rule::ColSpan => location.column = span,
                    _ => location.row = span,
                }
                Ok(())
            }
            Rule::LineClamp => {
                self.out.refinement.text.line_clamp = Some(count(v)?.into());
                overflow(&mut self.out, Both, Overflow::Hidden);
                Ok(())
            }
            Rule::BackdropBlur => {
                self.out.refinement.backdrop_blur = Some(px(blur_radius(v)?));
                Ok(())
            }
            Rule::Blur => {
                self.out.refinement.blur = Some(px(blur_radius(v)?));
                Ok(())
            }
            Rule::FontFeatures => {
                // `font-features-[…]` comes bracketed, `[font-feature-settings:…]` without.
                let css = arbitrary(v).unwrap_or_else(|| v.replace('_', " "));
                let add = feature_settings(&css).ok_or(
                    "expected OpenType features: font-features-['ss01','cv11'] or \
                     [font-feature-settings:'ss01'_1,'cv11'_0]",
                )?;
                features(&mut self.out, &[], add);
                Ok(())
            }
            Rule::TextShadow => {
                let (base, modifier) = split_modifier(v);
                if let Some(layers) = lookup(TEXT_SHADOWS, base) {
                    self.text_shadow =
                        Some(layers.iter().map(|l| preset_text_shadow(*l)).collect());
                    // `text-shadow-lg/20` replaces each layer's alpha.
                    self.text_shadow_alpha = modifier.map(modifier_alpha).transpose()?;
                    return Ok(());
                }
                if let Some(shadows) =
                    arbitrary(v).and_then(|a| super::object::text_shadow(&a).ok())
                {
                    self.text_shadow = Some(shadows);
                    return Ok(());
                }
                self.text_shadow_color = Some((class_color(v)?, format!("text-shadow-{v}")));
                Ok(())
            }
            Rule::Aspect => {
                let ratio = match v {
                    "square" => Some(1.),
                    "video" => Some(16. / 9.),
                    _ => fraction(v).or_else(|| {
                        arbitrary(v).and_then(|a| fraction(&a.replace(' ', "")).or_else(|| num(&a)))
                    }),
                }
                .ok_or("expected square, video, 4/3 or [4/3]")?;
                self.out.refinement.aspect_ratio = Some(ratio);
                Ok(())
            }
        }
    }

    fn text(&mut self, v: &str) -> Result<(), String> {
        let (base, modifier) = split_modifier(v);
        let size = match TEXT_SIZES.iter().find(|(name, ..)| *name == base) {
            Some((_, rem, line_height)) => {
                self.size_leading = Some(*line_height);
                Some(Len::Px(rem * 16.))
            }
            None => arbitrary(base)
                .filter(|a| css_color(a).is_none())
                .and_then(|a| css_len(&a)),
        };
        if let Some(size) = size {
            self.out.set_len(LenProp::FontSize, size)?;
            if let Some(m) = modifier {
                self.leading = Some(leading(m).ok_or_else(|| format!("bad line height '/{m}'"))?);
            }
            return Ok(());
        }
        let align = match v {
            "left" | "start" => Some(TextAlign::Left),
            "center" => Some(TextAlign::Center),
            "right" | "end" => Some(TextAlign::Right),
            _ => None,
        };
        if let Some(align) = align {
            self.out.refinement.text.text_align = Some(align);
            return Ok(());
        }
        let color = class_color(v)
            .map_err(|e| format!("{e} (text-* takes a size xs…9xl, an alignment, or a color)"))?;
        self.out.set_color(ColorProp::Text, color);
        Ok(())
    }

    fn finish(mut self) -> Parsed {
        if let Some(ratio) = self.size_leading {
            self.out.refinement.text.line_height = Some(gpui::relative(ratio));
        }
        if let Some(len) = self.leading
            && let Err(message) = self.out.set_len(LenProp::LineHeight, len)
        {
            self.diagnose("leading", message);
        }
        match (self.gradient, self.stop_token.take()) {
            (Some((shape, space)), token) => {
                let stops = match (self.listed_stops.take(), token) {
                    (Some(stops), Some(token)) => {
                        self.diagnose(&token, "the gradient lists its stops already".into());
                        stops
                    }
                    (Some(stops), None) => stops,
                    // Tailwind's stop positions default to 0%, 50% and 100%; a via-* position
                    // without a via-* color adds no stop.
                    (None, _) => (self.stops.into_iter().zip([0., 0.5, 1.]))
                        .filter(|(stop, default)| *default != 0.5 || stop.color.is_some())
                        .map(|(stop, default)| Stop {
                            position: stop.position.or(Some(default)),
                            ..stop
                        })
                        .collect(),
                };
                // A missing stop is `#0000`, a legacy color.
                let legacy = stops.iter().all(|s| s.color.is_none() || s.legacy);
                let color_space = space.unwrap_or(match legacy {
                    true => ColorSpace::Srgb,
                    false => ColorSpace::Oklab,
                });
                let colors = gradient_colors(
                    stops.iter().map(|s| s.color).collect(),
                    self.out
                        .refinement
                        .background
                        .as_ref()
                        .and_then(|f| f.color()?.as_solid()),
                );
                let positions = stop_positions(stops.iter().map(|s| s.position).collect());
                let stops: Vec<_> = (colors.into_iter().zip(positions))
                    .map(|(color, position)| GradientStop { color, position })
                    .collect();
                let gpui_stops: Vec<_> = (stops.iter())
                    .map(|s| linear_color_stop(s.color, s.position))
                    .collect();
                let background = match shape {
                    GradientShape::Linear(direction) => {
                        let degrees = match direction {
                            GradientDirection::Angle(a) => a,
                            GradientDirection::Corner(Corner::TopRight) => 45.,
                            GradientDirection::Corner(Corner::BottomRight) => 135.,
                            GradientDirection::Corner(Corner::BottomLeft) => 225.,
                            GradientDirection::Corner(Corner::TopLeft) => 315.,
                        };
                        linear_gradient_stops(degrees, &gpui_stops)
                    }
                    GradientShape::Radial { center } => {
                        let [rx, ry] = farthest_corner(center);
                        let [x, y] = center;
                        radial_gradient(gpui::point(x, y), gpui::size(rx, ry), &gpui_stops)
                    }
                };
                self.out.refinement.background = Some(background.color_space(color_space).into());
                self.out.gradient = Some(Gradient {
                    shape,
                    stops,
                    color_space,
                });
            }
            (None, Some(token)) => self.diagnose(
                &token,
                "gradient stops need a direction; add bg-linear-to-r (or bg-linear-<angle>)".into(),
            ),
            (None, None) => {}
        }
        match (self.shadow.take(), self.shadow_color.take()) {
            (Some(mut shadows), color) => {
                for shadow in &mut shadows {
                    shadow.color = match (color.as_ref(), self.shadow_alpha) {
                        (Some((c, _)), alpha) => c.opacity(alpha.unwrap_or(1.)),
                        (None, Some(a)) => Hsla { a, ..shadow.color },
                        (None, None) => shadow.color,
                    };
                }
                self.out.refinement.box_shadow = Some(shadows);
            }
            (None, Some((_, token))) => self.diagnose(
                &token,
                "a shadow color needs a shadow size, e.g. shadow-lg".into(),
            ),
            (None, None) => {}
        }
        match (self.text_shadow.take(), self.text_shadow_color.take()) {
            (Some(mut shadows), color) => {
                for shadow in &mut shadows {
                    shadow.color = match (color.as_ref(), self.text_shadow_alpha) {
                        (Some((c, _)), alpha) => c.opacity(alpha.unwrap_or(1.)),
                        (None, Some(a)) => Hsla { a, ..shadow.color },
                        (None, None) => shadow.color,
                    };
                }
                self.out.refinement.text.text_shadow = Some(shadows);
            }
            (None, Some((_, token))) => self.diagnose(
                &token,
                "a text shadow color needs a text shadow size, e.g. text-shadow-lg".into(),
            ),
            (None, None) => {}
        }
        self.out
    }
}

fn preset_shadow([x, y, blur, spread, alpha]: Layer) -> BoxShadow {
    gpui_shadow([x, y, blur, spread], gpui::black().opacity(alpha), false)
}

fn preset_text_shadow([x, y, blur, alpha]: [f32; 4]) -> TextShadow {
    gpui_text_shadow([x, y, blur], gpui::black().opacity(alpha))
}

fn count(v: &str) -> Result<u16, String> {
    v.parse::<u16>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| format!("expected a positive whole number, not '{v}'"))
}

/// A CSS position's one or two parts as [x, y]: `top` is `center top`, `top left` is `left top`.
fn position_parts(s: &str) -> Option<[&str; 2]> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    let vertical = |k: &str| matches!(k, "top" | "bottom");
    let horizontal = |k: &str| matches!(k, "left" | "right");
    // A lone vertical keyword sets y; a vertical keyword first (or horizontal second) swaps.
    match parts.as_slice() {
        [a] if vertical(a) => Some(["center", a]),
        [a] => Some([a, "center"]),
        [a, b] if vertical(a) || horizontal(b) => Some([b, a]),
        [a, b] => Some([a, b]),
        _ => None,
    }
}

/// A position keyword as a fraction of the box.
fn position_keyword(k: &str) -> Option<f32> {
    match k {
        "left" | "top" => Some(0.),
        "center" => Some(0.5),
        "right" | "bottom" => Some(1.),
        _ => None,
    }
}

/// CSS `transform-origin`: one or two keywords/percentages, e.g. `top`, `25% 75%`, `top left`.
pub(super) fn origin_pair(s: &str) -> Option<[f32; 2]> {
    let [x, y] = position_parts(s)?.map(|k| position_keyword(k).or_else(|| ratio(k)));
    Some([x?, y?])
}

/// CSS `object-position`: one or two keywords, percentages or lengths, e.g. `30% 20%`, `top left`.
pub(super) fn object_position(s: &str) -> Option<[Offset; 2]> {
    let [x, y] = position_parts(s)?.map(|k| match position_keyword(k) {
        Some(fraction) => Some(Offset::Fraction(fraction)),
        None => match css_len(k)? {
            Len::Px(v) => Some(Offset::Px(v)),
            Len::Frac(f) => Some(Offset::Fraction(f)),
            Len::Em(_) | Len::Auto => None,
        },
    });
    Some([x?, y?])
}

/// Gradient stop colors as CSS renders them. A background color set alongside the gradient is
/// composited under every stop, since GPUI has one background. GPUI interpolates two stops
/// unpremultiplied, so there a transparent stop fades the other stop's color (transparent black
/// would go grey).
fn gradient_colors(colors: Vec<Option<Hsla>>, base: Option<Hsla>) -> Vec<Hsla> {
    let mut colors: Vec<_> = (colors.into_iter())
        .map(|c| c.unwrap_or_else(gpui::transparent_black))
        .collect();
    if let [from, to] = colors[..] {
        let fade = |stop: Hsla, other: Hsla| match stop.a == 0. && other.a > 0. {
            true => Hsla { a: 0., ..other },
            false => stop,
        };
        colors = vec![fade(from, to), fade(to, from)];
    }
    (colors.into_iter())
        .map(|stop| base.map_or(stop, |base| over(stop, base)))
        .collect()
}

/// CSS stop positions: the first defaults to 0 and the last to 1, others without one are spread
/// evenly between their neighbors, and none is before the one ahead of it.
fn stop_positions(positions: Vec<Option<f32>>) -> Vec<f32> {
    let last = positions.len() - 1;
    let mut out: Vec<f32> = Vec::with_capacity(positions.len());
    for (i, position) in positions.iter().enumerate() {
        let p = match *position {
            Some(p) => p,
            None if i == 0 => 0.,
            None if i == last => 1.,
            None => {
                let (next, end) = (i + 1..=last)
                    .find_map(|j| positions[j].map(|p| (j, p)))
                    .unwrap_or((last, 1.));
                let previous = out[i - 1];
                previous + (end - previous) / (next - i + 1) as f32
            }
        };
        out.push(out.last().map_or(p, |previous| previous.max(p)));
    }
    out
}

/// `/srgb` or `/oklab` on a gradient class.
fn interpolation(modifier: Option<&str>) -> Result<Option<ColorSpace>, String> {
    match modifier {
        None => Ok(None),
        Some("oklab") => Ok(Some(ColorSpace::Oklab)),
        Some("srgb") => Ok(Some(ColorSpace::Srgb)),
        Some(m) => Err(format!(
            "unsupported interpolation '/{m}'; use /srgb or /oklab"
        )),
    }
}

/// CSS gradient arguments, as in `linear-gradient(…)`: an optional shape (a linear direction, or
/// `at <position>` for a radial gradient), then the stops, if any (`#f00 40%`, `sky-500`).
fn gradient_args(args: &str, radial: bool) -> Result<(GradientShape, Option<Vec<Stop>>), String> {
    let parts: Vec<_> = split_top_level(args, ',').collect();
    let (shape, stops) = match parts.split_first() {
        Some((first, rest)) if stop(first).is_none() => (Some(*first), rest),
        _ => (None, &parts[..]),
    };
    let shape = match (shape, radial) {
        (None, false) => GradientShape::Linear(GradientDirection::Angle(180.)),
        (None, true) => GradientShape::Radial { center: [0.5; 2] },
        (Some(s), false) => GradientShape::Linear(linear_direction(s).ok_or_else(|| {
            format!("can't parse '{s}': expected an angle (135deg) or a side (to right)")
        })?),
        (Some(s), true) => {
            let words: Vec<_> = s.split_whitespace().collect();
            let at = words.iter().position(|w| *w == "at").unwrap_or(words.len());
            let center = match &words[at..] {
                [] => Some([0.5; 2]),
                [_, position @ ..] => origin_pair(&position.join(" ")),
            };
            match center {
                Some(center)
                    if (words[..at].iter())
                        .all(|w| matches!(*w, "ellipse" | "farthest-corner")) =>
                {
                    GradientShape::Radial { center }
                }
                _ => {
                    return Err(format!(
                        "can't parse '{s}': expected `at <position>` (bg-radial-[at_25%_75%]); \
                         only the default ellipse is supported"
                    ));
                }
            }
        }
    };
    if stops.is_empty() {
        return Ok((shape, None));
    }
    if !(2..=MAX_GRADIENT_STOPS).contains(&stops.len()) {
        return Err(format!(
            "a gradient has 2 to {MAX_GRADIENT_STOPS} stops, not {}",
            stops.len()
        ));
    }
    let stops = (stops.iter())
        .map(|s| {
            stop(s).ok_or_else(|| {
                format!("can't parse stop '{s}': expected a color and an optional %, like #f00 40%")
            })
        })
        .collect::<Result<_, _>>()?;
    Ok((shape, Some(stops)))
}

/// A CSS color stop: a color and an optional percentage.
fn stop(s: &str) -> Option<Stop> {
    let parts: Vec<_> = split_top_level(s, ' ').collect();
    let (color, position) = match parts[..] {
        [color] => (color, None),
        [color, position] => (
            color,
            Some(position.strip_suffix('%').and_then(num)? / 100.),
        ),
        _ => return None,
    };
    Some(Stop {
        color: Some(css_color(color)?),
        legacy: is_legacy(color),
        position,
    })
}

/// A linear gradient's direction: an angle, or `to <side>`/`to <corner>`.
fn linear_direction(s: &str) -> Option<GradientDirection> {
    let Some(sides) = s.strip_prefix("to ") else {
        return angle(s).map(GradientDirection::Angle);
    };
    let mut key: Vec<char> = (sides.split_whitespace())
        .map(|side| {
            matches!(side, "top" | "right" | "bottom" | "left").then(|| side.chars().next())?
        })
        .collect::<Option<_>>()?;
    // `to left top` is `to top left`.
    if let [first @ ('l' | 'r'), second] = key[..] {
        key = vec![second, first];
    }
    lookup(DIRECTIONS, &key.into_iter().collect::<String>())
}
