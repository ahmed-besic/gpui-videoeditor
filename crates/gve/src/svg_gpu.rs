//! SVGs drawn as GPUI paths instead of resvg rasters (#82), on hardware GPUs (see
//! `render::svg_route`). Only the nodes in this subset: paths filled or stroked with a color or a padded linear or radial gradient of 2 to 4 stops (radial: focus at
//! the center, not rotated), group transforms, and clip paths of one path (not nested) where
//! clipping each shape matches clipping the group. Anything else (group opacity, masks, filters, blend modes, patterns, images, text, and
//! gradients resvg would interpolate differently) is rasterized by resvg, which then draws the same
//! picture on every frame where only the paths around it move.

use gpui::{
    Background, Bounds, FillOptions, FillRule, Hsla, LinearColorStop, Path, PathBuilder, PathStyle,
    Pixels, Rgba, linear_color_stop, linear_gradient_stops, point, px, radial_gradient, size,
};
use std::{
    hash::{DefaultHasher, Hash as _, Hasher as _},
    rc::Rc,
};
use usvg::tiny_skia_path::{self as skia, PathSegment, PathStroker, Transform};

/// What an SVG is drawn as, bottom to top.
pub enum Part {
    Shape(Shape),
    /// Neighboring nodes outside the subset, each with the transformation of the group it's in.
    Raster(Vec<(usvg::Node, Transform)>),
}

pub struct Shape {
    pub path: Path,
    pub color: Background,
    /// What `color`'s gradient is laid out over (see `Window::paint_svg_path`).
    pub gradient_box: Bounds<Pixels>,
    pub clip: Option<Rc<Path>>,
    /// Its control points' bounds in logical px.
    bounds: Box2,
}

/// Left, top, right, bottom.
type Box2 = [f32; 4];

fn meet(a: Box2, b: Box2) -> Option<Box2> {
    let both = [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ];
    (both[0] <= both[2] && both[1] <= both[3]).then_some(both)
}

/// `tree`'s parts, its shapes drawn into `target` (logical px), or `None` if it's all one raster.
pub fn parts(tree: &usvg::Tree, target: Bounds<Pixels>) -> Option<Vec<Part>> {
    let svg = tree.size();
    let base = Transform::from_row(
        f32::from(target.size.width) / svg.width(),
        0.,
        0.,
        f32::from(target.size.height) / svg.height(),
        f32::from(target.origin.x),
        f32::from(target.origin.y),
    );
    // A blend mode needs what's under it in the same raster.
    if blends(tree.root()) {
        return None;
    }
    let mut parts = Vec::new();
    split(tree.root(), base, Transform::identity(), &mut parts)?;
    let shapes = parts.iter().any(|p| matches!(p, Part::Shape(_)));
    (shapes || parts.is_empty()).then_some(parts)
}

/// `g`'s children as shapes where they're in the subset, and as rasters where not. `base` places
/// the SVG in its target, and `parent` the group in the SVG. `None` if `g` is drawn as one layer.
fn split(g: &usvg::Group, base: Transform, parent: Transform, parts: &mut Vec<Part>) -> Option<()> {
    if layered(g) || g.clip_path().is_some() {
        return None;
    }
    let ts = parent.pre_concat(g.transform());
    for node in g.children() {
        let mut shapes = Vec::new();
        if self::node(node, base.pre_concat(ts), None, &mut shapes).is_some() {
            parts.extend(shapes.into_iter().map(Part::Shape));
            continue;
        }
        if let usvg::Node::Group(child) = node
            && split(child, base, ts, parts).is_some()
        {
            continue;
        }
        match parts.last_mut() {
            Some(Part::Raster(nodes)) => nodes.push((node.clone(), ts)),
            _ => parts.push(Part::Raster(vec![(node.clone(), ts)])),
        }
    }
    Some(())
}

fn blends(g: &usvg::Group) -> bool {
    g.children().iter().any(|node| {
        matches!(node, usvg::Node::Group(g)
            if g.blend_mode() != usvg::BlendMode::Normal || blends(g))
    })
}

/// Tells `nodes` from any others drawn, so that their raster can be kept while the rest of their
/// SVG changes: with the SVG's `size`, which they're scaled from. `None` with an embedded image,
/// which `Debug` doesn't show.
pub fn key(size: usvg::Size, nodes: &[(usvg::Node, Transform)]) -> Option<u64> {
    fn has_image(node: &usvg::Node) -> bool {
        let mut found = matches!(node, usvg::Node::Image(_));
        node.subroots(|root| found |= root.children().iter().any(has_image));
        if let usvg::Node::Group(g) = node {
            found |= g.children().iter().any(has_image);
        }
        found
    }
    if nodes.iter().any(|(node, _)| has_image(node)) {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    format!("{size:?}{nodes:?}").hash(&mut hasher);
    Some(hasher.finish())
}

/// Group opacity, masks, filters and blend modes composite the group as a layer.
fn layered(g: &usvg::Group) -> bool {
    g.opacity().get() != 1.
        || g.blend_mode() != usvg::BlendMode::Normal
        || g.mask().is_some()
        || !g.filters().is_empty()
}

fn node(
    node: &usvg::Node,
    ts: Transform,
    clip: Option<&Rc<Path>>,
    shapes: &mut Vec<Shape>,
) -> Option<()> {
    match node {
        usvg::Node::Group(child) => group(child, ts, clip, shapes),
        usvg::Node::Path(p) => path(p, ts, clip, shapes),
        usvg::Node::Image(_) | usvg::Node::Text(_) => None,
    }
}

fn group(
    g: &usvg::Group,
    parent: Transform,
    clip: Option<&Rc<Path>>,
    shapes: &mut Vec<Shape>,
) -> Option<()> {
    if layered(g) {
        return None;
    }
    let ts = parent.pre_concat(g.transform());
    let own;
    let mut edges = Vec::new();
    let clip = match (g.clip_path(), clip) {
        (None, clip) => clip,
        // Nested clips would need their intersection.
        (Some(_), Some(_)) => return None,
        (Some(clip), None) => {
            let (path, moved) = clip_path(clip, ts)?;
            (own, edges) = (path, edge_boxes(&moved));
            Some(&own)
        }
    };
    let first = shapes.len();
    for child in g.children() {
        node(child, ts, clip, shapes)?;
    }
    // resvg clips the group as one layer. Clipping each shape instead matches it except where
    // two shapes overlap at the clip's antialiased edge: there the lower one shows through.
    if g.clip_path().is_some() {
        let clipped = &shapes[first..];
        for (i, a) in clipped.iter().enumerate() {
            for b in &clipped[i + 1..] {
                if let Some([l, t, r, b]) = meet(a.bounds, b.bounds)
                    && edges
                        .iter()
                        .any(|&e| meet(e, [l - 1., t - 1., r + 1., b + 1.]).is_some())
                {
                    return None;
                }
            }
        }
    }
    Some(())
}

/// A clip path of exactly one filled path, as resvg draws it: in the clipped group's space.
fn clip_path(clip: &usvg::ClipPath, ts: Transform) -> Option<(Rc<Path>, skia::Path)> {
    fn collect<'a>(
        g: &'a usvg::Group,
        ts: Transform,
        out: &mut Vec<(&'a usvg::Path, Transform)>,
    ) -> Option<()> {
        for node in g.children() {
            match node {
                usvg::Node::Group(child) if child.clip_path().is_none() => {
                    collect(child, ts.pre_concat(child.transform()), out)?
                }
                // resvg draws an aliased clip with hard edges.
                usvg::Node::Path(p) if !p.rendering_mode().use_shape_antialiasing() => {
                    return None;
                }
                usvg::Node::Path(p) if p.is_visible() && p.fill().is_some() => out.push((p, ts)),
                usvg::Node::Path(_) => {}
                _ => return None,
            }
        }
        Some(())
    }
    if clip.clip_path().is_some() {
        return None;
    }
    let mut paths = Vec::new();
    collect(clip.root(), ts.pre_concat(clip.transform()), &mut paths)?;
    let [(p, ts)] = paths[..] else {
        return None;
    };
    let (path, moved) = build(p.data(), ts, p.fill()?.rule())?;
    Some((Rc::new(path), moved))
}

/// A box around each of `path`'s segments, control points included.
fn edge_boxes(path: &skia::Path) -> Vec<Box2> {
    let (mut start, mut at) = (skia::Point::zero(), skia::Point::zero());
    let mut boxes = Vec::new();
    for segment in path.segments() {
        let to = match segment {
            PathSegment::MoveTo(p) => {
                (start, at) = (p, p);
                continue;
            }
            PathSegment::LineTo(p) => vec![p],
            PathSegment::QuadTo(a, p) => vec![a, p],
            PathSegment::CubicTo(a, b, p) => vec![a, b, p],
            PathSegment::Close => vec![start],
        };
        let mut b = [at.x, at.y, at.x, at.y];
        for p in &to {
            b = [b[0].min(p.x), b[1].min(p.y), b[2].max(p.x), b[3].max(p.y)];
        }
        at = to[to.len() - 1];
        boxes.push(b);
    }
    boxes
}

fn path(
    p: &usvg::Path,
    ts: Transform,
    clip: Option<&Rc<Path>>,
    shapes: &mut Vec<Shape>,
) -> Option<()> {
    if !p.is_visible() {
        return Some(());
    }
    // Aliased shapes would differ at every edge.
    if !p.rendering_mode().use_shape_antialiasing() {
        return None;
    }
    let fill = match p.fill() {
        Some(fill) => Some((
            build(p.data(), ts, fill.rule())?,
            paint(fill.paint(), fill.opacity().get(), ts)?,
        )),
        None => None,
    };
    let stroke = match p.stroke() {
        // Dashed and stroked in user space, so a non-uniform scale stretches it as in resvg.
        Some(stroke) => {
            let scale = PathStroker::compute_resolution_scale(&ts);
            let style = stroke.to_tiny_skia();
            let outline = match &style.dash {
                Some(dash) => (p.data().dash(dash, scale)).and_then(|d| d.stroke(&style, scale)),
                None => p.data().stroke(&style, scale),
            };
            match outline {
                Some(outline) => Some((
                    build(&outline, ts, usvg::FillRule::NonZero)?,
                    paint(stroke.paint(), stroke.opacity().get(), ts)?,
                )),
                None => None,
            }
        }
        None => None,
    };
    let order = match p.paint_order() {
        usvg::PaintOrder::FillAndStroke => [fill, stroke],
        usvg::PaintOrder::StrokeAndFill => [stroke, fill],
    };
    for ((path, moved), (color, gradient_box)) in order.into_iter().flatten() {
        let b = moved.bounds();
        shapes.push(Shape {
            path,
            color,
            gradient_box,
            clip: clip.cloned(),
            bounds: [b.left(), b.top(), b.right(), b.bottom()],
        });
    }
    Some(())
}

/// `data` moved by `ts` into a GPUI path, and the moved `data`.
fn build(data: &skia::Path, ts: Transform, rule: usvg::FillRule) -> Option<(Path, skia::Path)> {
    let fill_rule = match rule {
        usvg::FillRule::NonZero => FillRule::NonZero,
        usvg::FillRule::EvenOdd => FillRule::EvenOdd,
    };
    let mut builder = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions { fill_rule }));
    let at = |p: skia::Point| point(px(p.x), px(p.y));
    let moved = data.clone().transform(ts)?;
    for segment in moved.segments() {
        match segment {
            PathSegment::MoveTo(p) => builder.move_to(at(p)),
            PathSegment::LineTo(p) => builder.line_to(at(p)),
            PathSegment::QuadTo(ctrl, p) => builder.curve_to(at(p), at(ctrl)),
            PathSegment::CubicTo(a, b, p) => builder.cubic_bezier_to(at(p), at(a), at(b)),
            PathSegment::Close => builder.close(),
        }
    }
    Some((builder.build().ok()?, moved))
}

/// A paint and the box its gradient is laid out over, for a shape moved by `ts`.
fn paint(paint: &usvg::Paint, opacity: f32, ts: Transform) -> Option<(Background, Bounds<Pixels>)> {
    match paint {
        usvg::Paint::Color(c) => Some((color(*c, opacity).into(), Bounds::default())),
        usvg::Paint::LinearGradient(g) => {
            // GPUI interpolates 2 stops straight, like resvg, and more premultiplied.
            let stops = stops(g, opacity, g.stops().len() > 2)?;
            // SVG: t = (q - p1)·d / |d|², with q the point in gradient space. In logical px that's
            // t = k·p + h, which GPUI draws as its gradient at an angle over a square box whose
            // side is the gradient's length (GPUI: t = (p - center)·dir / side + 0.5).
            let i = ts.pre_concat(g.transform()).invert()?;
            let (dx, dy) = (g.x2() - g.x1(), g.y2() - g.y1());
            let len2 = dx * dx + dy * dy;
            let k = [
                (i.sx * dx + i.ky * dy) / len2,
                (i.kx * dx + i.sy * dy) / len2,
            ];
            let h = ((i.tx - g.x1()) * dx + (i.ty - g.y1()) * dy) / len2;
            let k2 = k[0] * k[0] + k[1] * k[1];
            if !(k2.is_finite() && k2 > 0.) {
                return None;
            }
            let side = 1. / k2.sqrt();
            let center = k.map(|k| k * (0.5 - h) / k2);
            let angle = k[1].atan2(k[0]).to_degrees() + 90.;
            let origin = point(px(center[0] - side / 2.), px(center[1] - side / 2.));
            Some((
                linear_gradient_stops(angle, &stops),
                Bounds::new(origin, size(px(side), px(side))),
            ))
        }
        usvg::Paint::RadialGradient(g) => {
            let n = ts.pre_concat(g.transform());
            let focused = g.fx() == g.cx() && g.fy() == g.cy() && g.fr().get() == 0.;
            // GPUI's radial gradients are axis-aligned ellipses.
            if !focused || n.kx != 0. || n.ky != 0. {
                return None;
            }
            let r = g.r().get();
            let center = [n.sx * g.cx() + n.tx, n.sy * g.cy() + n.ty];
            let radii = [(n.sx * r).abs(), (n.sy * r).abs()];
            if radii.contains(&0.) {
                return None;
            }
            let origin = point(px(center[0] - radii[0]), px(center[1] - radii[1]));
            Some((
                radial_gradient(point(0.5, 0.5), size(0.5, 0.5), &stops(g, opacity, true)?),
                Bounds::new(origin, size(px(2. * radii[0]), px(2. * radii[1]))),
            ))
        }
        usvg::Paint::Pattern(_) => None,
    }
}

/// The gradient's stops, if GPUI draws them like resvg: `premultiplied` interpolation differs
/// from resvg's between stops that change both color and opacity.
fn stops(
    g: &usvg::BaseGradient,
    opacity: f32,
    premultiplied: bool,
) -> Option<Vec<LinearColorStop>> {
    let stops = g.stops();
    let differs = |[a, b]: &[usvg::Stop; 2]| a.color() != b.color() && a.opacity() != b.opacity();
    if g.spread_method() != usvg::SpreadMethod::Pad
        || !(2..=4).contains(&stops.len())
        || (premultiplied && stops.array_windows().any(differs))
    {
        return None;
    }
    Some(
        (stops.iter())
            .map(|s| {
                linear_color_stop(
                    color(s.color(), s.opacity().get() * opacity),
                    s.offset().get(),
                )
            })
            .collect(),
    )
}

fn color(c: usvg::Color, alpha: f32) -> Hsla {
    let [r, g, b] = [c.red, c.green, c.blue].map(|v| f32::from(v) / 255.);
    Rgba { r, g, b, a: alpha }.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parts `body` is drawn as: whether each is a shape, or `None` if it's one raster.
    fn drawn(body: &str) -> Option<Vec<bool>> {
        let markup = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>
            <linearGradient id="two"><stop offset="0" stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient>
            <radialGradient id="fade"><stop offset="0" stop-color="red"/><stop offset="1" stop-opacity="0"/></radialGradient>
            <radialGradient id="off" fx="0.2"><stop offset="0" stop-color="red"/><stop offset="1" stop-color="blue"/></radialGradient>
            <clipPath id="disc"><circle cx="50" cy="50" r="40"/></clipPath>
            <clipPath id="half"><rect width="60" height="100"/></clipPath>
            <clipPath id="crisp"><circle cx="50" cy="50" r="40" shape-rendering="crispEdges"/></clipPath>
            <clipPath id="nested" clip-path="url(#disc)"><rect width="60" height="60"/></clipPath>
            </defs>{body}</svg>"#
        );
        let tree = usvg::Tree::from_str(&markup, &Default::default(), &Default::default()).unwrap();
        let target = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.)));
        let parts = parts(&tree, target)?;
        Some(parts.iter().map(|p| matches!(p, Part::Shape(_))).collect())
    }

    #[test]
    fn should_rasterize_only_what_paths_cant_draw() {
        let faded = r#"<g opacity="0.5"><rect width="50" height="50"/><rect width="9" height="9"/></g>"#;
        let line = r#"<path d="M0 0 L50 50" fill="none" stroke="red"/>"#;
        for (body, expected) in [
            (format!("{faded}{line}"), vec![false, true]),
            // Neighbors share a raster, and a plain group is taken apart.
            (
                format!(r#"<g transform="scale(2)">{line}{faded}{faded}</g>{line}"#),
                vec![true, false, true],
            ),
        ] {
            assert_eq!(drawn(&body), Some(expected), "{body}");
        }
        // What blends needs what's under it, so it's all one raster.
        let blended = r#"<g><rect width="9" height="9" style="mix-blend-mode:screen"/></g>"#;
        assert_eq!(drawn(&format!("{line}{blended}")), None);
    }

    #[test]
    fn should_draw_only_the_supported_subset_as_paths() {
        for (body, expected) in [
            (
                r#"<g transform="rotate(10)"><rect width="50" height="50" fill="red" stroke="blue"/></g>"#,
                true,
            ),
            (
                r#"<ellipse clip-path="url(#disc)" cx="50" cy="20" rx="60" ry="30" fill="url(#two)"/>"#,
                true,
            ),
            (
                r#"<g opacity="0.5"><rect width="50" height="50"/></g>"#,
                false,
            ),
            (
                r#"<rect clip-path="url(#nested)" width="50" height="50"/>"#,
                false,
            ),
            (
                r#"<path d="M0 0 L50 50" stroke="red" stroke-dasharray="4 2"/>"#,
                true,
            ),
            (
                r#"<circle cx="50" cy="50" r="40" fill="url(#off)"/>"#,
                false,
            ),
            (
                r#"<rect clip-path="url(#crisp)" width="50" height="50"/>"#,
                false,
            ),
            (
                r#"<circle cx="50" cy="50" r="40" fill="url(#fade)"/>"#,
                false,
            ),
            // Two shapes under one clip: exact unless they overlap where the clip's edge runs.
            (
                r#"<g clip-path="url(#disc)"><rect width="50" height="50"/><circle r="20"/></g>"#,
                false,
            ),
            (
                r#"<g clip-path="url(#disc)"><rect width="45" height="99"/><rect x="55" width="45" height="99"/></g>"#,
                true,
            ),
            (
                r#"<g clip-path="url(#half)"><rect x="10" y="30" width="40" height="40"/><circle cx="30" cy="50" r="9"/></g>"#,
                true,
            ),
        ] {
            assert_eq!(drawn(body).is_some(), expected, "{body}");
        }
    }
}
