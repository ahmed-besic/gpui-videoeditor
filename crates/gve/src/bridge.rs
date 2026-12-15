//! The plain-data node tree a scene returns, and its translation into GPUI elements.
//! Deliberately tiny: M1 replaces the hard-coded props with a Tailwind parser.

use gpui::{
    AnyElement, App, Bounds, FontWeight, IntoElement, ParentElement as _, PathBuilder, Pixels,
    Point, Rgba, Styled as _, Window, canvas, div, point, px,
};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Node {
    Div {
        #[serde(default)]
        props: DivProps,
        #[serde(default)]
        children: Vec<Node>,
    },
    Text {
        #[serde(default)]
        props: TextProps,
        #[serde(default)]
        children: Vec<String>,
    },
    Path {
        props: PathProps,
    },
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DivProps {
    x: Option<f32>,
    y: Option<f32>,
    w: Option<f32>,
    h: Option<f32>,
    flex: Option<FlexDirection>,
    gap: Option<f32>,
    p: Option<f32>,
    bg: Option<Color>,
    radius: Option<f32>,
    opacity: Option<f32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum FlexDirection {
    Row,
    Col,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextProps {
    size: Option<f32>,
    color: Option<Color>,
    weight: Option<f32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathProps {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    d: PathData,
    fill: Color,
    /// Degrees, about the box's center.
    #[serde(default)]
    rotate: f32,
}

/// SVG path data in the box's own coordinates. Only absolute `M`, `L` and `Z` (polygons).
#[derive(Debug, Deserialize)]
#[serde(try_from = "String")]
pub struct PathData(Vec<Vec<Point<Pixels>>>);

impl TryFrom<String> for PathData {
    type Error = String;
    fn try_from(d: String) -> Result<Self, String> {
        let spaced = ["M", "L", "Z", "z"]
            .iter()
            .fold(d.replace(',', " "), |s, c| s.replace(c, &format!(" {c} ")));
        let mut tokens = spaced.split_whitespace();
        let mut subpaths: Vec<Vec<_>> = Vec::new();
        let bad = || format!("unsupported path data (only absolute M, L, Z): {d}");
        while let Some(token) = tokens.next() {
            match token {
                "M" => subpaths.push(Vec::new()),
                "L" | "Z" | "z" => {}
                x => {
                    let y = tokens.next().unwrap_or_default();
                    let (Ok(x), Ok(y)) = (x.parse(), y.parse()) else {
                        return Err(bad());
                    };
                    subpaths
                        .last_mut()
                        .ok_or_else(bad)?
                        .push(point(px(x), px(y)));
                }
            }
        }
        Ok(Self(subpaths))
    }
}

/// `#rrggbb` or `#rrggbbaa`.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(try_from = "String")]
pub struct Color(Rgba);

impl TryFrom<String> for Color {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        let hex = s
            .strip_prefix('#')
            .ok_or_else(|| format!("color must start with #: {s}"))?;
        let value = u32::from_str_radix(hex, 16).map_err(|_| format!("bad color: {s}"))?;
        match hex.len() {
            6 => Ok(Self(gpui::rgb(value))),
            8 => Ok(Self(gpui::rgba(value))),
            _ => Err(format!("color must be #rrggbb or #rrggbbaa: {s}")),
        }
    }
}

pub fn element(node: Node) -> AnyElement {
    match node {
        Node::Div { props, children } => {
            let DivProps {
                x,
                y,
                w,
                h,
                flex,
                gap,
                p,
                bg,
                radius,
                opacity,
            } = props;
            let mut el = div();
            if x.is_some() || y.is_some() {
                el = el
                    .absolute()
                    .left(px(x.unwrap_or(0.)))
                    .top(px(y.unwrap_or(0.)));
            }
            if let Some(w) = w {
                el = el.w(px(w));
            }
            if let Some(h) = h {
                el = el.h(px(h));
            }
            match flex {
                Some(FlexDirection::Row) => el = el.flex().flex_row(),
                Some(FlexDirection::Col) => el = el.flex().flex_col(),
                None => {}
            }
            if let Some(gap) = gap {
                el = el.gap(px(gap));
            }
            if let Some(p) = p {
                el = el.p(px(p));
            }
            if let Some(Color(bg)) = bg {
                el = el.bg(bg);
            }
            if let Some(radius) = radius {
                el = el.rounded(px(radius));
            }
            if let Some(opacity) = opacity {
                el = el.opacity(opacity);
            }
            el.children(children.into_iter().map(element))
                .into_any_element()
        }
        Node::Text { props, children } => {
            let TextProps {
                size,
                color,
                weight,
            } = props;
            let mut el = div();
            if let Some(size) = size {
                el = el.text_size(px(size));
            }
            if let Some(Color(color)) = color {
                el = el.text_color(color);
            }
            if let Some(weight) = weight {
                el = el.font_weight(FontWeight(weight));
            }
            el.child(children.concat()).into_any_element()
        }
        Node::Path { props } => {
            let PathProps {
                x,
                y,
                w,
                h,
                d: PathData(subpaths),
                fill: Color(fill),
                rotate,
            } = props;
            let paint = move |bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
                let mut builder = PathBuilder::fill();
                for subpath in &subpaths {
                    builder.add_polygon(subpath, true);
                }
                // Rotate about the box's center.
                builder.translate(point(px(-w / 2.), px(-h / 2.)));
                builder.rotate(rotate);
                builder.translate(bounds.center());
                match builder.build() {
                    Ok(path) => window.paint_path(path, fill),
                    Err(e) => eprintln!("path tessellation failed: {e}"),
                }
            };
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .child(canvas(|_, _, _| {}, paint).size_full())
                .into_any_element()
        }
    }
}
