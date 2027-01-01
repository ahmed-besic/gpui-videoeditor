//! Tailwind v4 classes and a CSS-like style object → a GPUI `StyleRefinement`, plus the few
//! things GPUI can't hold yet (transforms, letter-spacing, text-transform, object-fit).
//!
//! Semantics: 1rem = 16px, spacing unit 4px, lengths are emitted in px. Within `class`, a
//! narrower utility beats a broader one regardless of order (`pt-8 p-4` keeps pt-8), as in
//! Tailwind; otherwise the later class wins. The `style` object overrides all classes.
//! `w-screen`/`h-screen` mean 100% of the parent (scenes put the root at the video size).
//! Display isn't defaulted here: GPUI defaults to flex, CSS to block; the bridge decides.
//! Never panics: every unknown or unsupported input becomes a `Diagnostic`.

mod class;
mod color;
mod object;
mod palette;
#[cfg(test)]
mod tests;

pub use color::{EXPECTED_COLOR, css_color};
use gpui::{
    AbsoluteLength, ColorSpace, CornersRefinement, DefiniteLength, EdgesRefinement, FontWeight,
    Hsla, Length, SizeRefinement, StyleRefinement, px, relative,
};
use serde_json::{Map, Value};

#[derive(Clone, Debug, Default)]
pub struct Parsed {
    pub refinement: StyleRefinement,
    pub transform: Transform,
    /// A rotation or `translateZ` is set, even to 0: another frame may turn it.
    pub turns: bool,
    /// For `img`/`video`.
    pub object_fit: Option<ObjectFit>,
    /// For `img`/`video`: where the content sits in its box (x, y); `None` centres it.
    pub object_position: Option<[Offset; 2]>,
    /// Kept apart because `em` resolves against the declaring element's font size (the bridge
    /// knows it). Cascades like CSS.
    pub letter_spacing: Option<LetterSpacing>,
    /// GPUI has no text-transform; the bridge applies it to text content. Cascades like CSS.
    pub text_transform: Option<TextTransform>,
    /// GPUI only wraps; the bridge collapses whitespace in text content. Cascades like CSS.
    pub white_space_collapse: Option<WhiteSpaceCollapse>,
    /// The `bg-linear-*` or `bg-radial-*` gradient, exactly. `refinement.background` also holds
    /// it as a GPUI gradient (corner directions approximated as 45° multiples) for consumers that
    /// ignore this.
    pub gradient: Option<Gradient>,
    /// The display class is inline-level (`inline-flex`, `inline-grid`, `inline-block`): the box
    /// shrinks to its content instead of filling a block parent's width.
    pub inline: bool,
    /// Paint order among siblings; ties paint in document order.
    pub z_index: i32,
    /// `overlap-ok`: `gve check` accepts text here overlapping other text. Draws nothing.
    pub overlap_ok: bool,
    pub diagnostics: Vec<Diagnostic>,
}

/// A gradient with colors as rendered: any background color is already composited under the
/// stops, and of two stops a transparent one already carries the other one's color.
#[derive(Debug, Clone, PartialEq)]
pub struct Gradient {
    pub shape: GradientShape,
    /// 2 to `gpui::MAX_GRADIENT_STOPS`, in order.
    pub stops: Vec<GradientStop>,
    pub color_space: ColorSpace,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GradientShape {
    Linear(GradientDirection),
    /// CSS's default ellipse, through the farthest corner, around `center` (fractions of the box).
    Radial {
        center: [f32; 2],
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GradientDirection {
    /// CSS degrees: 0 = to top, clockwise, in 0..360.
    Angle(f32),
    /// `to top right` etc., whose angle depends on the box's aspect ratio.
    Corner(Corner),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Corner {
    TopRight,
    BottomRight,
    BottomLeft,
    TopLeft,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradientStop {
    pub color: Hsla,
    /// A fraction of the gradient line, or of the radial gradient's radii.
    pub position: f32,
}

/// The radii of CSS's default radial gradient shape around `center`: the ellipse through the
/// farthest corner with the closest sides' aspect ratio. As fractions of the box, they're the same
/// for every box size.
pub fn farthest_corner([x, y]: [f32; 2]) -> [f32; 2] {
    let near = [x.min(1. - x).abs(), y.min(1. - y).abs()];
    let far = [x.max(1. - x).abs(), y.max(1. - y).abs()];
    // A center on an edge flattens the ellipse, as in browsers.
    let ratio = match near[0] / near[1] {
        r if r.is_nan() => 1.,
        r => r.clamp(1e-6, 1e6),
    };
    let ry = (far[0] / ratio).hypot(far[1]);
    [ry * ratio, ry]
}

/// CSS individual transforms: translate, then rotate, then scale, then Tailwind's `transform`
/// list (`rotateX() rotateY() rotateZ()`), all about `origin`. The 3D properties a parent sets for its children
/// (`perspective`, `transform-style`) and `backface-visibility` ride along.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub translate_x: Offset,
    pub translate_y: Offset,
    /// px, toward the viewer.
    pub translate_z: f32,
    /// Degrees, clockwise.
    pub rotate: f32,
    /// Degrees: a positive angle tips the top away.
    pub rotate_x: f32,
    /// Degrees: a positive angle turns the right side away.
    pub rotate_y: f32,
    /// Degrees, clockwise, after `rotate_y` (and so after scale): `rotate-z-*`.
    pub rotate_z: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    /// Fractions of the element's own box; (0.5, 0.5) is the center.
    pub origin_x: f32,
    pub origin_y: f32,
    /// How far, in px, the viewer is from the children; `None` for none.
    pub perspective: Option<f32>,
    /// Where the viewer looks at the children from, in fractions of the box.
    pub perspective_origin: [f32; 2],
    /// `transform-3d`: the children stay in this element's 3D space.
    pub preserve_3d: bool,
    /// `backface-hidden`.
    pub backface_hidden: bool,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            translate_x: Offset::Px(0.),
            translate_y: Offset::Px(0.),
            translate_z: 0.,
            rotate: 0.,
            rotate_x: 0.,
            rotate_y: 0.,
            rotate_z: 0.,
            scale_x: 1.,
            scale_y: 1.,
            origin_x: 0.5,
            origin_y: 0.5,
            perspective: None,
            perspective_origin: [0.5, 0.5],
            preserve_3d: false,
            backface_hidden: false,
        }
    }
}

/// A translation: pixels, or a fraction of the element's own width/height (`-translate-x-1/2`).
/// As an object position, a fraction is a CSS percentage: that point of the content sits at that
/// point of the box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Offset {
    Px(f32),
    Fraction(f32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LetterSpacing {
    Px(f32),
    /// Relative to the font size of the element that declares it.
    Em(f32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TextTransform {
    None,
    Uppercase,
    Lowercase,
    Capitalize,
}

/// CSS `white-space-collapse`: what happens to spaces and newlines in text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WhiteSpaceCollapse {
    /// Runs of spaces and newlines become one space.
    Collapse,
    /// `whitespace-pre-line`: newlines break the line; runs of spaces become one.
    PreserveBreaks,
    /// `whitespace-pre-wrap`: newlines and spaces are kept.
    Preserve,
}

/// GVE's copy of `gpui::ObjectFit`, which isn't `Copy`/`PartialEq`/`Debug`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ObjectFit {
    Fill,
    Contain,
    Cover,
    ScaleDown,
    None,
}

impl From<ObjectFit> for gpui::ObjectFit {
    fn from(fit: ObjectFit) -> Self {
        match fit {
            ObjectFit::Fill => Self::Fill,
            ObjectFit::Contain => Self::Contain,
            ObjectFit::Cover => Self::Cover,
            ObjectFit::ScaleDown => Self::ScaleDown,
            ObjectFit::None => Self::None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Diagnostic {
    /// The class token, or `style.<key>: <value>`.
    pub input: String,
    pub message: String,
}

#[cfg(test)]
pub fn parse(class: &str, style: &Map<String, Value>) -> Parsed {
    finish(parse_class(class), class, style)
}

pub fn parse_class(class: &str) -> Parsed {
    class::parse(class)
}

pub fn finish(mut parsed: Parsed, class: &str, style: &Map<String, Value>) -> Parsed {
    if !style.is_empty() {
        object::apply(&mut parsed, style);
    }
    // Tailwind v4 borders default to currentColor, which we only know if this element sets it.
    let s = &mut parsed.refinement;
    let w = &s.border_widths;
    let has_border = [&w.top, &w.right, &w.bottom, &w.left]
        .into_iter()
        .any(|w| w.is_some_and(|w| !w.is_zero()));
    if has_border && s.border_color.is_none() {
        match s.text.color {
            Some(color) => s.border_color = Some(color),
            None => parsed.diagnostics.push(Diagnostic {
                input: class.trim().into(),
                message: "border has no color (Tailwind v4 defaults to currentColor, which isn't \
                          known here); add border-<color>"
                    .into(),
            }),
        }
    }
    parsed
}

/// A parsed length before it's narrowed to what a property accepts.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Len {
    Px(f32),
    /// Of the parent (sizes, insets), own box (translate) or font size (line height).
    Frac(f32),
    Em(f32),
    Auto,
}

impl std::ops::Neg for Len {
    type Output = Self;
    fn neg(self) -> Self {
        match self {
            Len::Px(v) => Len::Px(-v),
            Len::Frac(v) => Len::Frac(-v),
            Len::Em(v) => Len::Em(-v),
            Len::Auto => Len::Auto,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Side {
    All,
    X,
    Y,
    Top,
    Right,
    Bottom,
    Left,
}

#[derive(Debug, Clone, Copy)]
enum Corners {
    All,
    Top,
    Right,
    Bottom,
    Left,
    TopLeft,
    TopRight,
    BottomRight,
    BottomLeft,
}

#[derive(Debug, Clone, Copy)]
enum Axis {
    Both,
    X,
    Y,
}

#[derive(Debug, Clone, Copy)]
enum LenProp {
    Padding(Side),
    Margin(Side),
    Inset(Side),
    BorderWidth(Side),
    Radius(Corners),
    Gap(Axis),
    Size(Axis),
    MinSize(Axis),
    MaxSize(Axis),
    Basis,
    Translate(Axis),
    TranslateZ,
    FontSize,
    LineHeight,
    LetterSpacing,
}

#[derive(Debug, Clone, Copy)]
enum NumProp {
    Opacity,
    Rotate,
    RotateX,
    RotateY,
    RotateZ,
    Scale(Axis),
    Grow,
    Shrink,
    FontWeight,
    Brightness,
    Contrast,
    Grayscale,
    Saturate,
}

#[derive(Debug, Clone, Copy)]
enum ColorProp {
    Background,
    Text,
    Border,
}

impl Side {
    /// [top, right, bottom, left]
    fn edges(self) -> [bool; 4] {
        match self {
            Side::All => [true; 4],
            Side::X => [false, true, false, true],
            Side::Y => [true, false, true, false],
            Side::Top => [true, false, false, false],
            Side::Right => [false, true, false, false],
            Side::Bottom => [false, false, true, false],
            Side::Left => [false, false, false, true],
        }
    }
}

impl Corners {
    /// [top-left, top-right, bottom-right, bottom-left]
    fn corners(self) -> [bool; 4] {
        match self {
            Corners::All => [true; 4],
            Corners::Top => [true, true, false, false],
            Corners::Right => [false, true, true, false],
            Corners::Bottom => [false, false, true, true],
            Corners::Left => [true, false, false, true],
            Corners::TopLeft => [true, false, false, false],
            Corners::TopRight => [false, true, false, false],
            Corners::BottomRight => [false, false, true, false],
            Corners::BottomLeft => [false, false, false, true],
        }
    }
}

impl Axis {
    /// [x, y]
    fn axes(self) -> [bool; 2] {
        match self {
            Axis::Both => [true, true],
            Axis::X => [true, false],
            Axis::Y => [false, true],
        }
    }
}

impl LenProp {
    /// How many values this sets. Broader inputs apply first so narrower ones override them.
    fn rank(self) -> u8 {
        let count = match self {
            LenProp::Padding(s)
            | LenProp::Margin(s)
            | LenProp::Inset(s)
            | LenProp::BorderWidth(s) => s.edges().iter().filter(|e| **e).count(),
            LenProp::Radius(c) => c.corners().iter().filter(|c| **c).count(),
            LenProp::Gap(a)
            | LenProp::Size(a)
            | LenProp::MinSize(a)
            | LenProp::MaxSize(a)
            | LenProp::Translate(a) => a.axes().iter().filter(|a| **a).count(),
            _ => 1,
        };
        count as u8
    }
}

impl NumProp {
    fn rank(self) -> u8 {
        match self {
            NumProp::Scale(Axis::Both) => 2,
            _ => 1,
        }
    }
}

fn set_edges<T: Clone + Default + std::fmt::Debug + PartialEq>(
    e: &mut EdgesRefinement<T>,
    side: Side,
    v: T,
) {
    let [t, r, b, l] = side.edges();
    for (on, slot) in [
        (t, &mut e.top),
        (r, &mut e.right),
        (b, &mut e.bottom),
        (l, &mut e.left),
    ] {
        if on {
            *slot = Some(v.clone());
        }
    }
}

fn set_corners<T: Clone + Default + std::fmt::Debug + PartialEq>(
    c: &mut CornersRefinement<T>,
    corner: Corners,
    v: T,
) {
    let [tl, tr, br, bl] = corner.corners();
    for (on, slot) in [
        (tl, &mut c.top_left),
        (tr, &mut c.top_right),
        (br, &mut c.bottom_right),
        (bl, &mut c.bottom_left),
    ] {
        if on {
            *slot = Some(v.clone());
        }
    }
}

fn set_axes<T: Clone + Default + std::fmt::Debug + PartialEq>(
    s: &mut SizeRefinement<T>,
    axis: Axis,
    v: T,
) {
    let [x, y] = axis.axes();
    if x {
        s.width = Some(v.clone());
    }
    if y {
        s.height = Some(v);
    }
}

fn length(len: Len) -> Result<Length, String> {
    match len {
        Len::Px(v) => Ok(px(v).into()),
        Len::Frac(f) => Ok(relative(f).into()),
        Len::Auto => Ok(Length::Auto),
        Len::Em(_) => Err("em isn't supported here; use px or rem".into()),
    }
}

fn definite(len: Len) -> Result<DefiniteLength, String> {
    match length(len)? {
        Length::Definite(d) => Ok(d),
        Length::Auto => Err("auto isn't valid here".into()),
    }
}

fn absolute(len: Len) -> Result<AbsoluteLength, String> {
    match len {
        Len::Px(v) => Ok(px(v).into()),
        Len::Frac(_) => Err("percentages aren't valid here; use px or rem".into()),
        Len::Auto => Err("auto isn't valid here".into()),
        Len::Em(_) => Err("em isn't supported here; use px or rem".into()),
    }
}

impl Parsed {
    fn set_len(&mut self, prop: LenProp, len: Len) -> Result<(), String> {
        let s = &mut self.refinement;
        match prop {
            LenProp::Padding(side) => set_edges(&mut s.padding, side, definite(len)?),
            LenProp::Margin(side) => set_edges(&mut s.margin, side, length(len)?),
            LenProp::Inset(side) => set_edges(&mut s.inset, side, length(len)?),
            LenProp::BorderWidth(side) => set_edges(&mut s.border_widths, side, absolute(len)?),
            LenProp::Radius(corner) => set_corners(&mut s.corner_radii, corner, absolute(len)?),
            LenProp::Gap(axis) => set_axes(&mut s.gap, axis, definite(len)?),
            LenProp::Size(axis) => set_axes(&mut s.size, axis, length(len)?),
            LenProp::MinSize(axis) => set_axes(&mut s.min_size, axis, length(len)?),
            LenProp::MaxSize(axis) => set_axes(&mut s.max_size, axis, length(len)?),
            LenProp::Basis => s.flex_basis = Some(length(len)?),
            LenProp::Translate(axis) => {
                let offset = match len {
                    Len::Px(v) => Offset::Px(v),
                    Len::Frac(f) => Offset::Fraction(f),
                    Len::Em(_) | Len::Auto => {
                        return Err("translate takes px, rem or a fraction of the element".into());
                    }
                };
                let [x, y] = axis.axes();
                if x {
                    self.transform.translate_x = offset;
                }
                if y {
                    self.transform.translate_y = offset;
                }
            }
            LenProp::TranslateZ => match len {
                Len::Px(v) => {
                    self.transform.translate_z = v;
                    self.turns = true;
                }
                _ => return Err("translate-z takes px or rem".into()),
            },
            LenProp::FontSize => s.text.font_size = Some(absolute(len)?),
            // A fraction (unitless or em) is a multiple of the font size, as in CSS.
            LenProp::LineHeight => {
                s.text.line_height = Some(match len {
                    Len::Em(e) => relative(e),
                    len => definite(len)?,
                })
            }
            LenProp::LetterSpacing => {
                self.letter_spacing = Some(match len {
                    Len::Px(v) => LetterSpacing::Px(v),
                    Len::Em(e) => LetterSpacing::Em(e),
                    Len::Frac(_) | Len::Auto => {
                        return Err("letter-spacing takes px, rem or em".into());
                    }
                })
            }
        }
        Ok(())
    }

    fn set_num(&mut self, prop: NumProp, n: f32) {
        use NumProp::{Rotate, RotateX, RotateY, RotateZ};
        self.turns |= matches!(prop, Rotate | RotateX | RotateY | RotateZ);
        let s = &mut self.refinement;
        match prop {
            NumProp::Opacity => s.opacity = Some(n.clamp(0., 1.)),
            NumProp::Rotate => self.transform.rotate = n,
            NumProp::RotateX => self.transform.rotate_x = n,
            NumProp::RotateY => self.transform.rotate_y = n,
            NumProp::RotateZ => self.transform.rotate_z = n,
            NumProp::Scale(axis) => {
                let [x, y] = axis.axes();
                if x {
                    self.transform.scale_x = n;
                }
                if y {
                    self.transform.scale_y = n;
                }
            }
            NumProp::Grow => s.flex_grow = Some(n),
            NumProp::Shrink => s.flex_shrink = Some(n),
            NumProp::FontWeight => s.text.font_weight = Some(FontWeight(n)),
            NumProp::Brightness => s.color_filter.get_or_insert_default().brightness = n.max(0.),
            NumProp::Contrast => s.color_filter.get_or_insert_default().contrast = n.max(0.),
            NumProp::Grayscale => {
                s.color_filter.get_or_insert_default().grayscale = n.clamp(0., 1.)
            }
            NumProp::Saturate => s.color_filter.get_or_insert_default().saturate = n.max(0.),
        }
    }

    fn set_color(&mut self, prop: ColorProp, color: Hsla) {
        let s = &mut self.refinement;
        match prop {
            ColorProp::Background => {
                s.background = Some(color.into());
                self.gradient = None;
            }
            ColorProp::Text => s.text.color = Some(color),
            ColorProp::Border => s.border_color = Some(color),
        }
    }
}

/// Shared value grammar.
fn num(s: &str) -> Option<f32> {
    s.parse::<f32>().ok().filter(|n| n.is_finite())
}

/// `px`, `rem`, `%`, `em`, or a bare number (px).
fn css_len(s: &str) -> Option<Len> {
    let s = s.trim();
    if s == "auto" {
        return Some(Len::Auto);
    }
    if let Some(v) = s.strip_suffix("px") {
        return num(v).map(Len::Px);
    }
    if let Some(v) = s.strip_suffix("rem") {
        return num(v).map(|v| Len::Px(v * 16.));
    }
    if let Some(v) = s.strip_suffix("em") {
        return num(v).map(Len::Em);
    }
    if let Some(v) = s.strip_suffix('%') {
        return num(v).map(|v| Len::Frac(v / 100.));
    }
    num(s).map(Len::Px)
}

/// Degrees from `45`, `45deg`, `0.5turn`, `1rad` or `100grad`.
fn angle(s: &str) -> Option<f32> {
    let s = s.trim();
    if let Some(v) = s.strip_suffix("deg") {
        return num(v);
    }
    if let Some(v) = s.strip_suffix("turn") {
        return num(v).map(|v| v * 360.);
    }
    if let Some(v) = s.strip_suffix("grad") {
        return num(v).map(|v| v * 0.9);
    }
    if let Some(v) = s.strip_suffix("rad") {
        return num(v).map(f32::to_degrees);
    }
    num(s)
}

/// A number, or a percentage as a fraction.
fn ratio(s: &str) -> Option<f32> {
    match s.trim().strip_suffix('%') {
        Some(v) => num(v).map(|v| v / 100.),
        None => num(s.trim()),
    }
}

/// The closest candidate within edit distance 2, for "did you mean" hints.
fn suggest<'a>(input: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    candidates
        .into_iter()
        .map(|c| (levenshtein(input, c), c))
        .filter(|(d, _)| *d <= 2 && *d < input.len())
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}
