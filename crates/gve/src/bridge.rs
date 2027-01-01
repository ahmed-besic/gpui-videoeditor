//! Node tree → GPUI elements, laid out the way a browser lays out the same Tailwind:
//! - An element without a display class (or with `block`) is a block: a flex column whose
//!   children stretch across it and never grow or shrink. `flex` defaults to a row, as in CSS.
//!   Inline-level boxes (`inline-flex`, `inline-grid`, `inline-block`) shrink to their content.
//! - Vertical margins of adjacent block siblings collapse as in CSS. A parent's margin doesn't
//!   collapse with its first or last child's (not implemented).
//! - In a block, consecutive text and inline spans form one rich text block. In a flex or grid
//!   container every child is its own item (CSS blockifies them), so a span there is a box, as
//!   is a span with a block-level display or absolute position.
//! - `img`, `svg` and `video` are blocks (Tailwind preflight); `img` and `video` also get
//!   `max-w-full`. A video's frame is decoded while painting, at one size per clip (its own,
//!   scaled down to fit the canvas); the GPU scales it to the element.
//! - `translate`, `rotate`, `scale` and `transform-origin` become GPUI style properties, so
//!   GPUI transforms the element and its children when painting; layout ignores them, as in CSS.
//! - `z-*` reorders the painting of siblings only: a child never leaves its parent's place.
//! - While probing (`gve inspect`, `gve check`), every element and text block also records its
//!   laid-out box at prepaint. Plain renders build no probes.

use std::{cell::RefCell, fmt, ops::Range, rc::Rc, time::Instant};

use gpui::{
    AbsoluteLength, AlignSelf, AnyElement, App, AvailableSpace, BackfaceVisibility, BlendMode,
    Bounds, ContentMask, Corners, DefiniteLength, DevicePixels, Display, Div, Edges, ElementId,
    FlexDirection, FontFeatureTag, FontFeatures, FontStyle, FontWeight, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, Length, MAX_SVG_RASTER_SIZE, MissingGlyph, Overflow,
    ParentElement as _, Pixels, Point, Position, Radians, Refineable as _, SharedString, Size,
    Style, StyleRefinement, Styled as _, StyledText, SvgCell, SvgRenderer, TextAlign,
    TextStyleRefinement, TransformStyle, TransformationMatrix, Window, black, div, fill,
    linear_color_stop, linear_gradient_stops, point, px, radial_gradient, relative, size,
};

use crate::{
    assets::{self, About, Assets, Failure, Media, Part, Vector},
    style::{
        self, Corner, Gradient, GradientDirection, GradientShape, LetterSpacing, ObjectFit, Offset,
        Parsed, TextTransform, Transform, WhiteSpaceCollapse,
    },
    tree::{Element, Kind, Node},
};

/// 1rem. The parser emits px; this only converts stray rem lengths.
const REM: Pixels = px(16.);

pub struct Bridge<'a> {
    assets: &'a mut Assets,
    svg: SvgRenderer,
    probes: Option<Probes>,
    /// How many elements built so far show what's behind them: a backdrop blur or a blend mode.
    see_through: usize,
}

/// Where probed elements record their boxes during one draw.
pub type Probes = Rc<RefCell<ProbeLog>>;

#[derive(Default)]
pub struct ProbeLog {
    /// In paint order (siblings by z-index): every parent comes before its children.
    pub boxes: Vec<Measured>,
    /// The probed elements being prepainted, innermost last.
    stack: Vec<usize>,
}

/// An element or text block as laid out and painted, in video px.
pub struct Measured {
    /// `div[0] > text[1]`, or `#id`: the path warnings use.
    pub path: String,
    /// This element's own step of the path: `div[2]` or `#id`.
    pub segment: String,
    /// The element's `Source`; a text block's is the element it's in.
    pub source: Option<String>,
    pub tag: &'static str,
    /// A sequence's name, or a media element's `src`.
    pub name: Option<String>,
    pub text: Option<String>,
    pub parent: Option<usize>,
    /// The layout box, before transforms.
    pub layout: Bounds<Pixels>,
    /// The axis-aligned box it paints in, after its own and its ancestors' transforms.
    pub bounds: Bounds<Pixels>,
    /// Text: the box its lines paint in (after transforms), which may stick out of `bounds`.
    pub ink: Option<Bounds<Pixels>>,
    /// `ink` before transforms, like `layout`.
    pub ink_layout: Option<Bounds<Pixels>>,
    /// The ancestors' overflow clip, intersected with the canvas.
    pub mask: Bounds<Pixels>,
    /// The nearest ancestor that clips its content.
    pub clipper: Option<usize>,
    /// Its own opacity times its ancestors'; 0 if it's `unseen`.
    pub opacity: f32,
    /// Why it isn't drawn, or isn't measured, under a 3D transform (its own or an ancestor's).
    pub unseen: Option<Unseen>,
    /// Text drawn shorter than written (`truncate`, `line-clamp-*`).
    pub truncated: bool,
    /// It clips its content (`overflow-hidden`).
    pub clips: bool,
    /// It clips while rotated, which clips to the rotated box's bounds (a renderer limit).
    pub rotated_clip: bool,
    /// Painted rotated or scaled (its own transform or an ancestor's).
    pub warped: bool,
    /// Laid out in flow: not absolutely positioned.
    pub in_flow: bool,
    /// Its width and height are set (`w-*`, `h-*`, `size-*`), not sized by content.
    pub sized: [bool; 2],
    /// The content box (inside padding and border), before transforms, like `layout`.
    pub content: Bounds<Pixels>,
    /// What it paints behind its children.
    pub paint: Option<Paint>,
    /// It or an ancestor blends with what's under it, or is `invisible`.
    pub see_through: bool,
    /// Its background hides what's under `bounds`, but for its `opacity`.
    pub covers: bool,
    /// Text: its color.
    pub color: Option<Hsla>,
    /// Text: its characters no font covers, which draw as empty boxes.
    pub missing: Vec<String>,
    /// Text: spans give parts of it their own background.
    pub spans_paint: bool,
    /// It or an ancestor is marked `overlap-ok`.
    pub overlap_ok: bool,
    /// A sequence in a running transition to the next one (see `Kind::Sequence`).
    pub exiting: bool,
}

/// Why a box under a 3D transform isn't checked: checks treat it as not drawn.
#[derive(Clone, Copy, PartialEq)]
pub enum Unseen {
    /// Its back faces the viewer, and it (or an ancestor) is `backface-hidden`.
    TurnedAway,
    /// Part of it is behind the viewer, so its projected bounds are unbounded.
    BehindViewer,
}

/// What an element paints behind its children.
#[derive(Clone, Copy)]
pub enum Paint {
    Solid(Hsla),
    /// A gradient, image, SVG or video frame.
    Other,
}

/// A text block's lines as laid out.
struct Lines {
    ink: Bounds<Pixels>,
    truncated: bool,
    color: Hsla,
    missing: Vec<String>,
    spans_paint: bool,
}

/// What a probed element knows before layout.
struct Probe {
    probes: Probes,
    path: String,
    segment: String,
    source: Option<String>,
    tag: &'static str,
    name: Option<String>,
    text: Option<String>,
    /// An element's style (transform, opacity, overflow); `None` for text.
    style: Option<Box<Style>>,
    paint: Option<Paint>,
    /// The background is an opaque color or gradient.
    opaque: bool,
    overlap_ok: bool,
    exiting: bool,
}

impl Probe {
    /// Records the box laid out at `layout`, in the transformation and clip in effect.
    fn record(&self, layout: Bounds<Pixels>, lines: Option<Lines>, window: &Window) -> usize {
        let scale = window.scale_factor();
        let (transform, hidden) = self.style.as_ref().map_or_else(
            || (window.element_transformation(), false),
            |style| {
                let transformation = window.style_transformation(style, layout);
                (transformation.matrix, transformation.hidden)
            },
        );
        let mask = window.content_mask().bounds;
        let behind = |bounds: Bounds<Pixels>| {
            let bounds = bounds.scale(scale);
            [
                bounds.origin,
                bounds.top_right(),
                bounds.bottom_left(),
                bounds.bottom_right(),
            ]
            .iter()
            .any(|corner| !transform.is_in_front(corner.map(|v| v.0)))
        };
        let behind_viewer = !transform.is_affine()
            && (behind(layout) || lines.as_ref().is_some_and(|l| behind(l.ink)));
        // The bounds of the transformed (projected) box. One reaching behind the viewer is
        // unbounded: it's reported as its clip instead.
        let to_window = |bounds: Bounds<Pixels>| {
            let projected = transform
                .transform_bounds(bounds.scale(scale))
                .map(|v| px(v.0 / scale));
            match behind_viewer {
                true => projected.intersect(&mask),
                false => projected,
            }
        };
        let style = self.style.as_deref();
        let clips = style.is_some_and(|s| {
            [s.overflow.x, s.overflow.y]
                .iter()
                .any(|o| *o != Overflow::Visible)
        });
        let [[xx, xy], [yx, yy]] = transform.rotation_scale;
        let content = style.map_or(layout, |s| {
            let base = layout.size.width.into();
            let pad = |l: DefiniteLength| l.to_pixels(base, REM);
            let border = |l: AbsoluteLength| l.to_pixels(REM);
            let (p, b) = (&s.padding, &s.border_widths);
            let top_left =
                layout.origin + point(pad(p.left) + border(b.left), pad(p.top) + border(b.top));
            let bottom_right = (layout.bottom_right()
                - point(
                    pad(p.right) + border(b.right),
                    pad(p.bottom) + border(b.bottom),
                ))
            .max(&top_left);
            Bounds::from_corners(top_left, bottom_right)
        });
        let sized = |l: Length| l != Length::Auto;
        let mut log = self.probes.borrow_mut();
        let parent = log.stack.last().copied();
        let above = parent.map(|i| &log.boxes[i]);
        let unseen = match (hidden, behind_viewer) {
            (true, _) => Some(Unseen::TurnedAway),
            (_, true) => Some(Unseen::BehindViewer),
            _ => above.and_then(|a| a.unseen),
        };
        let upright = transform.is_affine() && xy.abs() <= 1e-4 && yx.abs() <= 1e-4;
        let see_through = above.is_some_and(|a| a.see_through)
            || style.is_some_and(|s| {
                s.blend_mode != BlendMode::Normal || s.visibility == gpui::Visibility::Hidden
            });
        let measured = Measured {
            path: self.path.clone(),
            segment: self.segment.clone(),
            source: self.source.clone(),
            tag: self.tag,
            name: self.name.clone(),
            text: self.text.clone(),
            parent,
            layout,
            bounds: to_window(layout),
            ink: lines.as_ref().map(|l| to_window(l.ink)),
            ink_layout: lines.as_ref().map(|l| l.ink),
            mask,
            clipper: above.and_then(|a| if a.clips { parent } else { a.clipper }),
            unseen,
            opacity: match unseen {
                Some(_) => 0.,
                None => {
                    above.map_or(1., |a| a.opacity) * style.and_then(|s| s.opacity).unwrap_or(1.)
                }
            },
            truncated: lines.as_ref().is_some_and(|l| l.truncated),
            clips,
            rotated_clip: clips && !upright,
            warped: !transform.is_affine()
                || [xx - 1., xy, yx, yy - 1.].iter().any(|v| v.abs() > 1e-4),
            in_flow: style.is_none_or(|s| s.position != Position::Absolute),
            sized: style.map_or([false; 2], |s| [sized(s.size.width), sized(s.size.height)]),
            content,
            paint: self.paint,
            see_through,
            covers: self.opaque && upright && !see_through,
            color: lines.as_ref().map(|l| l.color),
            spans_paint: lines.as_ref().is_some_and(|l| l.spans_paint),
            overlap_ok: self.overlap_ok || above.is_some_and(|a| a.overlap_ok),
            exiting: self.exiting,
            missing: lines.map_or(Vec::new(), |l| l.missing),
        };
        log.boxes.push(measured);
        log.boxes.len() - 1
    }
}

/// An element whose box is recorded at prepaint, before its children's.
struct Probed {
    inner: AnyElement,
    probe: Probe,
}

impl gpui::Element for Probed {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.inner.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let index = self.probe.record(bounds, None, window);
        self.probe.probes.borrow_mut().stack.push(index);
        self.inner.prepaint(window, cx);
        self.probe.probes.borrow_mut().stack.pop();
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.inner.paint(window, cx);
    }
}

/// What descendants inherit, as in CSS.
#[derive(Clone)]
struct Inherited {
    /// From `Assets::family`; `Assets::drawn_family` gives the one that draws it.
    family: SharedString,
    /// The text color: inline SVG's `currentColor`.
    color: Hsla,
    text_transform: TextTransform,
    white_space_collapse: WhiteSpaceCollapse,
    /// The font size, which `em` letter-spacing resolves against where it's declared (CSS).
    font_size: Pixels,
    font_weight: FontWeight,
    font_style: FontStyle,
    font_features: FontFeatures,
    /// It or an ancestor `turns`.
    turns: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Flow {
    Block,
    /// Flex or grid: every child is an item.
    Items,
}

/// Where an element is, for diagnostics: `#id`, or a tag path like `div[0] > span[2]`.
#[derive(Clone, Copy)]
struct Trail<'a> {
    parent: Option<&'a Trail<'a>>,
    tag: &'static str,
    index: usize,
    id: Option<&'a str>,
    source: Option<&'a str>,
}

impl Trail<'_> {
    /// This element's own step of the path.
    fn segment(&self) -> String {
        match self.id {
            Some(id) => format!("#{id}"),
            None => format!("{}[{}]", self.tag, self.index),
        }
    }
}

impl fmt::Display for Trail<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if let Some(id) = self.id {
            return write!(f, "#{id}");
        }
        if let Some(parent) = self.parent {
            write!(f, "{parent} > ")?;
        }
        write!(f, "{}[{}]", self.tag, self.index)
    }
}

fn tag(kind: &Kind) -> &'static str {
    match kind {
        Kind::Div {} => "div",
        Kind::Span {} => "span",
        Kind::Img { .. } => "img",
        Kind::Svg { .. } => "svg",
        Kind::Video { .. } => "video",
        Kind::Audio { .. } => "audio",
        Kind::Sequence { .. } => "sequence",
    }
}

/// An element's box; block siblings still adjust its margins.
struct Boxed {
    div: Div,
    /// Inline-level: sits in a line, so its margins don't collapse.
    inline: bool,
    z_index: i32,
    probe: Option<Probe>,
}

impl Boxed {
    fn into_element(self) -> AnyElement {
        let inner = self.div.into_any_element();
        match self.probe {
            Some(probe) => Probed { inner, probe }.into_any_element(),
            None => inner,
        }
    }
}

impl<'a> Bridge<'a> {
    pub fn new(cx: &'a mut App) -> Self {
        let svg = cx.svg_renderer();
        let assets = cx.global_mut::<Assets>();
        assets.begin_frame();
        Self {
            assets,
            svg,
            probes: None,
            see_through: 0,
        }
    }

    /// Records every element's and text block's laid-out box in `probes` when drawn.
    pub fn probing(mut self, probes: Probes) -> Self {
        self.probes = Some(probes);
        self
    }

    /// A text block's probe, if probing.
    fn text_probe(&self, trail: &Trail) -> Option<Probe> {
        self.probes.as_ref().map(|probes| Probe {
            probes: probes.clone(),
            path: trail.to_string(),
            segment: trail.segment(),
            source: trail.source.map(str::to_owned),
            tag: "text",
            name: None,
            text: None,
            style: None,
            paint: None,
            opaque: false,
            overlap_ok: false,
            exiting: false,
        })
    }

    /// The scene's root node, placed in a block.
    pub fn root(&mut self, node: &Node) -> Vec<AnyElement> {
        let inherited = Inherited {
            family: assets::SANS_SERIF.into(),
            color: black(),
            text_transform: TextTransform::None,
            white_space_collapse: WhiteSpaceCollapse::Collapse,
            font_size: REM,
            font_weight: FontWeight::NORMAL,
            font_style: FontStyle::Normal,
            font_features: FontFeatures::default(),
            turns: false,
        };
        self.children(std::slice::from_ref(node), Flow::Block, &inherited, None)
            .1
    }

    fn warn(&mut self, trail: &Trail, input: &str, message: &str) {
        self.warn_about(About::Style, trail, input, message);
    }

    fn warn_about(&mut self, about: About, trail: &Trail, input: &str, message: &str) {
        // Style values can change every frame; report each key once.
        let key_input = input.split_once(": ").map_or(input, |(key, _)| key);
        self.assets.report(
            format!("{trail}\0{key_input}\0{message}"),
            about,
            trail,
            trail.source,
            || format!("{input}: {message}"),
        );
    }

    /// Parses an element's styles, reporting its diagnostics.
    fn parse(&mut self, element: &Element, trail: &Trail) -> Parsed {
        let base = self.assets.parse_class(&element.class);
        let mut parsed = style::finish((*base).clone(), &element.class, &element.style);
        for d in std::mem::take(&mut parsed.diagnostics) {
            self.warn(trail, &d.input, &d.message);
        }
        parsed
    }

    /// Text, or a span that stays in the line: no display class and not absolutely positioned.
    /// Inline `style` objects never set `display` or `position`, so only `class` matters.
    fn is_inline(&mut self, node: &Node) -> bool {
        match node {
            Node::Text(_) => true,
            Node::Element(e) if matches!(e.kind, Kind::Span {}) => {
                let base = self.assets.parse_class(&e.class);
                let s = &base.refinement;
                s.display.is_none() && s.position != Some(Position::Absolute)
            }
            Node::Element(_) => false,
        }
    }

    /// The registered family that draws `family` at this weight and style. Warns once per face it
    /// lacks, naming the one text is drawn with instead.
    fn drawn_family(
        &mut self,
        trail: &Trail,
        family: &SharedString,
        weight: FontWeight,
        style: FontStyle,
    ) -> SharedString {
        let (weight, italic) = (weight.0.round() as u16, style != FontStyle::Normal);
        let family = self.assets.drawn_family(family, weight, italic);
        let Some((used, used_italic)) = self.assets.substitute_face(&family, weight, italic) else {
            return family;
        };
        let face = |weight, italic| format!("{weight}{}", if italic { " italic" } else { "" });
        self.assets.report(
            format!("{family}\0{weight}\0{italic}"),
            About::Asset,
            trail,
            trail.source,
            || {
                format!(
                    "{family} has no {} face (bundled or in fonts/); its text uses {}",
                    face(weight, italic),
                    face(used, used_italic)
                )
            },
        );
        family
    }

    /// A `<video>` or `<audio>`'s media key must be its own, and an audible one's file must be
    /// there: the frame fails otherwise, rather than the mix after every frame is rendered.
    fn check_media(&mut self, trail: &Trail, tag: &str, src: &str, key: &str, audible: bool) {
        if !self.assets.claim_media_key(key) {
            self.assets.fail(Failure {
                source: trail.source.map(str::to_owned),
                message: format!(
                    "{trail}: two <video>/<audio> elements have the media key '{key}'; give each \
                     <video>/<audio> a distinct key prop"
                ),
            });
        }
        if !audible {
            return;
        }
        let problem = match self.assets.probe(src) {
            Err(message) => message,
            Ok(info) if tag == "audio" && info.audio.is_none() => "it has no audio stream".into(),
            Ok(_) => return,
        };
        self.assets.fail(Failure {
            source: trail.source.map(str::to_owned),
            message: format!("{trail}: <{tag} src=\"{src}\">: {problem}"),
        });
    }

    /// Maps a CSS family to a registered one; unknown families warn and use the bundled sans.
    fn family(&mut self, name: &str, trail: &Trail) -> SharedString {
        self.assets.family(name).unwrap_or_else(|message| {
            self.warn_about(About::Asset, trail, "font-family", &message);
            assets::SANS.into()
        })
    }

    /// The children's z-indices, and the children, in document order.
    fn children(
        &mut self,
        nodes: &[Node],
        flow: Flow,
        inherited: &Inherited,
        parent: Option<&Trail>,
    ) -> (Vec<i32>, Vec<AnyElement>) {
        enum Item {
            Done(AnyElement),
            Box(Boxed),
        }
        let mut items = Vec::with_capacity(nodes.len());
        // The block box just before, whose bottom margin collapses with the next one's top.
        let mut previous_box: Option<usize> = None;
        let mut i = 0;
        while i < nodes.len() {
            let trail = Trail {
                parent,
                tag: "text",
                index: i,
                id: None,
                source: parent.and_then(|p| p.source),
            };
            if flow == Flow::Block && self.is_inline(&nodes[i]) {
                let mut end = i + 1;
                while end < nodes.len() && self.is_inline(&nodes[end]) {
                    end += 1;
                }
                let mut text = TextBlock::default();
                let base = TextStyleRefinement::default();
                self.inline(&nodes[i..end], &base, inherited, &mut text, &trail);
                if let Some(text) = text.finish(self.text_probe(&trail)) {
                    items.push(Item::Done(text));
                    previous_box = None;
                }
                i = end;
                continue;
            }
            match &nodes[i] {
                Node::Text(s) => {
                    let mut text = TextBlock::default();
                    text.push(s, inherited.text_transform, inherited.white_space_collapse);
                    items.extend(text.finish(self.text_probe(&trail)).map(Item::Done));
                }
                Node::Element(e) => {
                    let trail = Trail {
                        tag: tag(&e.kind),
                        id: e.id.as_deref(),
                        source: e.source.0.as_deref(),
                        ..trail
                    };
                    if let Some(mut boxed) = self.element(e, &trail, inherited, flow) {
                        let in_flow = boxed.div.style().position != Some(Position::Absolute);
                        if flow == Flow::Block && in_flow {
                            if boxed.inline {
                                previous_box = None;
                            } else {
                                if let Some(Item::Box(above)) = previous_box.map(|p| &mut items[p])
                                {
                                    collapse_margins(above.div.style(), boxed.div.style());
                                }
                                previous_box = Some(items.len());
                            }
                        }
                        items.push(Item::Box(boxed));
                    }
                }
            }
            i += 1;
        }
        items
            .into_iter()
            .map(|item| match item {
                Item::Done(element) => (0, element),
                Item::Box(boxed) => (boxed.z_index, boxed.into_element()),
            })
            .unzip()
    }

    /// Text and spans in a block, appended to one rich text block.
    fn inline(
        &mut self,
        nodes: &[Node],
        run: &TextStyleRefinement,
        inherited: &Inherited,
        text: &mut TextBlock,
        parent: &Trail,
    ) {
        for (index, node) in nodes.iter().enumerate() {
            match node {
                Node::Text(s) => {
                    let start = text.text.len();
                    text.push(s, inherited.text_transform, inherited.white_space_collapse);
                    if *run != TextStyleRefinement::default() && text.text.len() > start {
                        text.runs.push((start..text.text.len(), run.clone()));
                    }
                }
                Node::Element(e) => {
                    let trail = Trail {
                        parent: Some(parent),
                        tag: tag(&e.kind),
                        index,
                        id: e.id.as_deref(),
                        source: e.source.0.as_deref(),
                    };
                    if !matches!(e.kind, Kind::Span {}) {
                        self.warn(
                            &trail,
                            tag(&e.kind),
                            "only text and spans can be inside a span in a line of text; \
                             make the parent a flex container to place boxes beside text",
                        );
                        continue;
                    }
                    let Parsed {
                        refinement,
                        transform,
                        letter_spacing,
                        text_transform,
                        white_space_collapse,
                        z_index,
                        overlap_ok,
                        ..
                    } = self.parse(e, &trail);
                    if refinement.display == Some(Display::None) {
                        continue;
                    }
                    let mut span = refinement.text.clone();
                    if let Some(family) = &span.font_family {
                        span.font_family = Some(self.family(family, &trail));
                    }
                    span.background_color = refinement
                        .background
                        .as_ref()
                        .and_then(|f| f.color()?.as_solid());
                    if span.text_shadow.take().is_some() {
                        self.warn(
                            &trail,
                            &e.class,
                            "a line of text has one text shadow, so a span can't change it; put \
                             text-shadow-* on the block, or make the parent flex",
                        );
                    }
                    if span.font_size.is_some() || span.line_height.is_some() {
                        self.warn(
                            &trail,
                            &e.class,
                            "a line of text has one font size and line height, so a span can't \
                             change them; give the span its own block, or make the parent flex",
                        );
                    }
                    let box_style = StyleRefinement {
                        text: Default::default(),
                        background: None,
                        ..refinement
                    };
                    if box_style != StyleRefinement::default()
                        || transform != Transform::default()
                        || letter_spacing.is_some()
                        || z_index != 0
                        || overlap_ok
                    {
                        self.warn(
                            &trail,
                            &e.class,
                            "a span in a line of text only takes text styles (color, weight, \
                             italic, decoration, background, font family); make it a direct \
                             child of a flex container to style it as a box or space its letters",
                        );
                    }
                    let inherited = Inherited {
                        family: span.font_family.clone().unwrap_or(inherited.family.clone()),
                        text_transform: text_transform.unwrap_or(inherited.text_transform),
                        white_space_collapse: white_space_collapse
                            .unwrap_or(inherited.white_space_collapse),
                        ..inherited.clone()
                    };
                    if let Some(own) = &mut span.font_features {
                        let outer = run.font_features.as_ref();
                        *own = inherit_features(outer.unwrap_or(&inherited.font_features), own);
                    }
                    let face_changed = span.font_family.is_some()
                        || span.font_weight.is_some()
                        || span.font_style.is_some();
                    let mut run = run.clone().refined(span);
                    if face_changed {
                        let weight = run.font_weight.unwrap_or(inherited.font_weight);
                        let style = run.font_style.unwrap_or(inherited.font_style);
                        run.font_family =
                            Some(self.drawn_family(&trail, &inherited.family, weight, style));
                    }
                    self.inline(&e.children, &run, &inherited, text, &trail);
                }
            }
        }
    }

    fn element(
        &mut self,
        element: &Element,
        trail: &Trail,
        inherited: &Inherited,
        parent_flow: Flow,
    ) -> Option<Boxed> {
        match &element.kind {
            Kind::Audio { src, key, .. } => {
                self.check_media(trail, "audio", src, key, true);
                return None;
            }
            Kind::Video {
                src, key, muted, ..
            } => {
                self.check_media(trail, "video", src, key, !muted);
            }
            _ => {}
        }
        let Parsed {
            refinement,
            transform,
            turns,
            object_fit,
            object_position,
            letter_spacing,
            text_transform,
            white_space_collapse,
            gradient,
            inline,
            z_index,
            overlap_ok,
            ..
        } = self.parse(element, trail);

        let mut style = refinement;
        if let Kind::Sequence { .. } = element.kind {
            style.position.get_or_insert(Position::Absolute);
            style.inset.top.get_or_insert(px(0.).into());
            style.inset.right.get_or_insert(px(0.).into());
            style.inset.bottom.get_or_insert(px(0.).into());
            style.inset.left.get_or_insert(px(0.).into());
        }
        if let Kind::Img { .. } | Kind::Video { .. } = element.kind {
            style.max_size.width.get_or_insert(relative(1.).into());
        }
        transform_style(&mut style, transform);
        style.group_opacity = Some(true);

        let flow = match style.display {
            Some(Display::None) => return None,
            Some(Display::Flex | Display::Grid) => Flow::Items,
            None | Some(Display::Block) => {
                self.blockify(&mut style, &element.class, trail);
                Flow::Block
            }
        };
        if parent_flow == Flow::Block {
            style.flex_grow = Some(0.);
            style.flex_shrink = Some(0.);
            // Inline-level boxes sit at the start of the line at their content's width.
            if inline {
                style.align_self.get_or_insert(AlignSelf::FlexStart);
            }
        }

        let mut inherited = inherited.clone();
        // Turned, a clip is a rectangle, so it stays one in the frames where the angle is 0.
        inherited.turns |= turns;
        style.rounded_clip = Some(!inherited.turns);
        if let Some(family) = style.text.font_family.take() {
            inherited.family = self.family(&family, trail);
            style.text.font_family = Some(inherited.family.clone());
        }
        let text = &mut style.text;
        if text.font_family.is_some() || text.font_weight.is_some() || text.font_style.is_some() {
            inherited.font_weight = text.font_weight.unwrap_or(inherited.font_weight);
            inherited.font_style = text.font_style.unwrap_or(inherited.font_style);
            let (weight, style) = (inherited.font_weight, inherited.font_style);
            text.font_family = Some(self.drawn_family(trail, &inherited.family, weight, style));
        }
        if let Some(own) = &mut style.text.font_features {
            *own = inherit_features(&inherited.font_features, own);
            inherited.font_features = own.clone();
        }
        inherited.color = style.text.color.unwrap_or(inherited.color);
        inherited.text_transform = text_transform.unwrap_or(inherited.text_transform);
        inherited.white_space_collapse =
            white_space_collapse.unwrap_or(inherited.white_space_collapse);
        if let Some(size) = style.text.font_size {
            inherited.font_size = size.to_pixels(REM);
        }
        // GPUI's text cascade inherits it; `em` is resolved here, where it's declared.
        if let Some(spacing) = letter_spacing {
            let spacing = match spacing {
                LetterSpacing::Px(v) => px(v),
                LetterSpacing::Em(em) => inherited.font_size * em,
            };
            style.text.letter_spacing = Some(spacing.into());
        }

        let see_through = self.see_through;
        let mut children = Vec::new();
        let mut z_indices = Vec::new();
        let gradient_layer = gradient.is_some();
        let opaque_gradient =
            (gradient.as_ref()).is_some_and(|g| g.stops.iter().all(|stop| stop.color.a >= 0.99));
        if let Some(gradient) = gradient {
            // `refinement.background` holds an approximation; the layer paints it exactly.
            style.background = None;
            children.push(
                GradientLayer {
                    gradient,
                    radii: inner_radii(&style),
                }
                .into_any_element(),
            );
        }
        match &element.kind {
            Kind::Div {} | Kind::Span {} | Kind::Sequence { .. } => {
                let (z, nodes) = self.children(&element.children, flow, &inherited, Some(trail));
                // A gradient layer stays under every child.
                z_indices.extend(children.iter().map(|_| i32::MIN).chain(z));
                children.extend(nodes);
            }
            Kind::Img { src } => match self.assets.file(src, &self.svg) {
                Ok(media) => children.push(replaced(
                    &mut style,
                    media,
                    object_fit.unwrap_or(ObjectFit::Fill),
                    object_position.unwrap_or(CENTER),
                    parent_flow,
                )),
                Err(message) => {
                    self.warn_about(About::Asset, trail, &format!("src '{src}'"), &message)
                }
            },
            Kind::Svg { markup } => {
                // SVG text sets its own weight, so it gets the regular text's family.
                let family = self.assets.drawn_family(&inherited.family, 400, false);
                match self.assets.svg(markup, &family, inherited.color, &self.svg) {
                    Ok(vector) => {
                        for color in vector.unknown_colors.iter() {
                            self.warn(trail, color, style::EXPECTED_COLOR);
                        }
                        // Its attributes size it where no class or style does; without either
                        // it fills its container's width (CSS).
                        let (css, own) = (style.size.clone(), vector.attributes);
                        let fills = own == Size::default();
                        let width = own.width.or(fills.then(|| relative(1.)));
                        style.size.width = css.width.or(width.map(Length::from));
                        style.size.height = css.height.or(own.height.map(Length::from));
                        // It doesn't shrink below a size they give in px, but with a `shrink` class
                        // it does, however large its content.
                        let percent = [style.size.width, style.size.height].iter().any(|l| {
                            matches!(l, Some(Length::Definite(DefiniteLength::Fraction(_))))
                        });
                        if style.size != css && !percent && style.min_size == Default::default() {
                            match style.flex_shrink {
                                None => style.flex_shrink = Some(0.),
                                Some(_) => {
                                    style.min_size.width = Some(px(0.).into());
                                    style.min_size.height = Some(px(0.).into());
                                }
                            }
                        }
                        let (fit, position) = vector.fit;
                        let media = Media::Vector(vector);
                        children.push(replaced(&mut style, media, fit, position, parent_flow));
                    }
                    Err(message) => self.warn_about(About::Asset, trail, "markup", &message),
                }
            }
            Kind::Video { src, time, key, .. } => match self.assets.video(src, *time, key) {
                Ok(media) => children.push(replaced(
                    &mut style,
                    media,
                    // Browsers letterbox video by default.
                    object_fit.unwrap_or(ObjectFit::Contain),
                    object_position.unwrap_or(CENTER),
                    parent_flow,
                )),
                Err(message) => {
                    self.warn_about(About::Asset, trail, &format!("src '{src}'"), &message)
                }
            },
            Kind::Audio { .. } => {}
        }

        if style.backdrop_blur.is_some_and(|radius| radius > px(0.)) {
            self.see_through += 1;
        }
        style.moves_as_one = Some(self.see_through == see_through);
        if style
            .blend_mode
            .is_some_and(|mode| mode != BlendMode::Normal)
        {
            self.see_through += 1;
        }

        let probe = self.probes.as_ref().and_then(|probes| {
            let name = match &element.kind {
                // An inactive sequence is only a timeline marker.
                Kind::Sequence { .. } if element.children.is_empty() => return None,
                Kind::Sequence { name, .. } => Some(name.clone()),
                Kind::Img { src } | Kind::Video { src, .. } => Some(src.clone()),
                _ => None,
            };
            let mut full = Style::default();
            full.refine(&style);
            let paint = match (&element.kind, &full.background) {
                (Kind::Img { .. } | Kind::Svg { .. } | Kind::Video { .. }, _) => Some(Paint::Other),
                _ if gradient_layer => Some(Paint::Other),
                (_, Some(fill)) => Some(
                    fill.color()
                        .and_then(|c| c.as_solid())
                        .map_or(Paint::Other, Paint::Solid),
                ),
                (_, None) => None,
            };
            Some(Probe {
                probes: probes.clone(),
                path: trail.to_string(),
                segment: trail.segment(),
                source: trail.source.map(str::to_owned),
                tag: tag(&element.kind),
                name,
                text: None,
                style: Some(Box::new(full)),
                paint,
                opaque: opaque_gradient
                    || matches!(paint, Some(Paint::Solid(color)) if color.a >= 0.99),
                overlap_ok,
                exiting: matches!(element.kind, Kind::Sequence { exiting: true, .. }),
            })
        });
        let mut div = div();
        *div.style() = style;
        div = div.children(children);
        if !z_indices.is_sorted() {
            div = div.child_z_indices(z_indices);
        }
        Some(Boxed {
            div,
            inline,
            z_index,
            probe,
        })
    }

    /// CSS block flow as a flex column. Flex and grid alignment don't apply to a block.
    fn blockify(&mut self, style: &mut StyleRefinement, class: &str, trail: &Trail) {
        let ignored = style.flex_direction.is_some()
            || style.flex_wrap.is_some()
            || style.align_items.is_some()
            || style.align_content.is_some()
            || style.justify_content.is_some()
            || style.gap.width.is_some()
            || style.gap.height.is_some();
        if ignored {
            self.warn(
                trail,
                class,
                "flex/grid alignment, direction and gap have no effect without flex or grid; \
                 add flex (or grid)",
            );
        }
        style.display = Some(Display::Flex);
        style.flex_direction = Some(FlexDirection::Column);
        style.flex_wrap = None;
        style.align_items = None;
        style.align_content = None;
        style.justify_content = None;
        style.gap = Default::default();
    }
}

/// CSS margin collapsing between adjacent block siblings (px margins): positive margins
/// collapse to the larger, negative ones to the most negative, and a mix adds up.
/// An element's font features over those it inherits: its tags win, and its digit spacing
/// (`tnum`/`pnum`) replaces the inherited one, since CSS inherits `font-variant-numeric` and
/// `font-feature-settings` separately.
fn inherit_features(inherited: &FontFeatures, own: &FontFeatures) -> FontFeatures {
    let own = own.tag_value_list();
    let spacing = |tag: &FontFeatureTag| matches!(&tag.to_bytes(), b"tnum" | b"pnum");
    let replaced = |tag: &FontFeatureTag| {
        own.iter()
            .any(|(t, _)| t == tag || spacing(t) && spacing(tag))
    };
    let kept = inherited
        .tag_value_list()
        .iter()
        .filter(|(tag, _)| !replaced(tag));
    FontFeatures::new(kept.chain(own).copied())
}

fn collapse_margins(above: &mut StyleRefinement, below: &mut StyleRefinement) {
    let px_of = |margin: Option<Length>| match margin {
        None => Some(0.),
        Some(Length::Definite(DefiniteLength::Absolute(AbsoluteLength::Pixels(p)))) => {
            Some(f32::from(p))
        }
        Some(_) => None,
    };
    let (Some(a), Some(b)) = (px_of(above.margin.bottom), px_of(below.margin.top)) else {
        return;
    };
    let gap = match (a >= 0., b >= 0.) {
        (true, true) => a.max(b),
        (false, false) => a.min(b),
        _ => a + b,
    };
    above.margin.bottom = Some(px(gap).into());
    below.margin.top = Some(px(0.).into());
}

/// An `img` or `svg`'s content, which also sizes the element like CSS replaced content: an
/// auto width is the natural width (at most the space available), an auto or unresolvable
/// height follows the width's aspect ratio, and a set height gives an auto width its ratio.
fn replaced(
    style: &mut StyleRefinement,
    media: Media,
    fit: ObjectFit,
    position: [Offset; 2],
    parent: Flow,
) -> AnyElement {
    let natural = media.size();
    let auto = |l: Option<Length>| matches!(l, None | Some(Length::Auto));
    let (auto_width, auto_height) = (auto(style.size.width), auto(style.size.height));
    // A block doesn't stretch replaced content across itself.
    if parent == Flow::Block && auto_width {
        style.align_self.get_or_insert(AlignSelf::FlexStart);
    }
    let valid = natural.width > 0. && natural.height > 0.;
    // Only for an auto width: with both sizes set, taffy would turn `max-width` into a
    // max-height through the ratio and shrink the set height.
    if valid && auto_width && !auto_height {
        style
            .aspect_ratio
            .get_or_insert(natural.width / natural.height);
    }
    MediaContent {
        media,
        fit,
        position,
        radii: inner_radii(style),
        measured: valid,
        fixed_width: !auto_width,
    }
    .into_any_element()
}

/// The corner radii of the padding box: the element's radii less its border.
fn inner_radii(style: &StyleRefinement) -> Corners<Pixels> {
    let px_of = |l: Option<AbsoluteLength>| l.map_or(px(0.), |l| l.to_pixels(REM));
    let w = &style.border_widths;
    let border = [w.top, w.right, w.bottom, w.left]
        .map(px_of)
        .into_iter()
        .fold(px(0.), Pixels::max);
    let r = &style.corner_radii;
    let inner = |r| (px_of(r) - border).max(px(0.));
    Corners {
        top_left: inner(r.top_left),
        top_right: inner(r.top_right),
        bottom_right: inner(r.bottom_right),
        bottom_left: inner(r.bottom_left),
    }
}

/// Lays out a layer that fills its parent's padding box (`absolute inset-0`). Layers paint
/// inside the border, so no background bleeds through the border's antialiased edge.
fn layer(window: &mut Window, cx: &mut App) -> LayoutId {
    let mut style = Style::default();
    style.position = Position::Absolute;
    style.inset = Edges::all(px(0.).into());
    window.request_layout(style, [], cx)
}

/// Image or SVG content in its element's content box.
struct MediaContent {
    media: Media,
    fit: ObjectFit,
    position: [Offset; 2],
    radii: Corners<Pixels>,
    /// Lays out as the element's in-flow content, sized as `replaced` describes (an empty
    /// image just fills the padding box instead).
    measured: bool,
    /// The element's width is set, so the content fills it rather than keeping its natural width.
    fixed_width: bool,
}

impl gpui::Element for MediaContent {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        if !self.measured {
            return (layer(window, cx), ());
        }
        let natural = self.media.size();
        let ratio = natural.width / natural.height;
        let mut style = Style::default();
        style.flex_shrink = 0.;
        // Resolves only against a definite element height; otherwise it acts as auto.
        style.size.height = relative(1.).into();
        let fixed_width = self.fixed_width;
        let measure = move |known: Size<Option<Pixels>>,
                            available: Size<AvailableSpace>,
                            _: &mut Window,
                            _: &mut App| {
            // Taffy offers the space available as a known width while it sizes an auto-width
            // element; only a set width is the content's to fill.
            let space = known
                .width
                .or(match available.width {
                    AvailableSpace::Definite(width) => Some(width),
                    AvailableSpace::MinContent | AvailableSpace::MaxContent => None,
                })
                .map_or(f32::INFINITY, f32::from);
            let width = match (known.width, known.height) {
                (Some(width), _) if fixed_width => f32::from(width),
                (_, Some(height)) => (f32::from(height) * ratio).min(space),
                _ => natural.width.min(space),
            };
            let height = known.height.map_or(width / ratio, f32::from);
            size(px(width), px(height))
        };
        (window.request_measured_layout(style, measure), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        // An SVG's shapes are drawn between pixels as they are.
        if !matches!(self.media, Media::Vector(_)) {
            window.note_box(bounds);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let natural = match &self.media {
            Media::Vector(vector) => vector.drawn,
            media => media.size(),
        };
        let target = object_fit(self.fit, self.position, bounds, natural);
        let image = match &self.media {
            Media::Raster(image) => image.clone(),
            Media::Video(clip) => match cx.global_mut::<Assets>().video_frame(clip) {
                Some(image) => image,
                None => return,
            },
            Media::Vector(vector) => return self.paint_vector(vector, target, bounds, window, cx),
        };
        let radii = self.radii.clamp_radii_for_quad_size(bounds.size);
        // Fails only if the atlas can't allocate; the frame then lacks this image.
        let _ = window.paint_image(bounds, target, radii, image, 0, false);
    }
}

/// Into whole device pixels, where GPUI paints a raster: halves round toward zero, as in GPUI's
/// `round_to_device_pixel`.
fn snap(bounds: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
    let round = |v: f32| (v.abs() - 0.5).ceil().copysign(v);
    let snap = |p: Point<Pixels>| p.map(|v| px(round(f32::from(v) * scale) / scale));
    Bounds::from_corners(snap(bounds.origin), snap(bounds.bottom_right()))
}

impl MediaContent {
    /// Draws an SVG into `target`, of which `bounds` shows: as GPU paths where it can (#82), with
    /// rasters of the rest.
    fn paint_vector(
        &self,
        vector: &Vector,
        target: Bounds<Pixels>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let scale = window.scale_factor();
        let moved = window.element_transformation();
        let [[across, skew_x], [skew_y, down]] = moved.rotation_scale;
        let only_moves = moved.rotation_scale == TransformationMatrix::unit().rotation_scale;
        // Rounded corners need a raster, as does a transformation that does more than move and
        // zoom: what shows is cut off along the axes.
        let paths = moved.is_affine()
            && (skew_x, skew_y) == (0., 0.)
            && across.min(down) > 0.
            && self.radii == Corners::default();
        // A raster's pixels are the frame's, but for a zoom, so that's where the paths go.
        let placed = if only_moves { snap(target, scale) } else { target };
        let parts = match paths {
            true => cx.global_mut::<Assets>().parts(vector, placed),
            false => None,
        };
        // In a zoom, a gradient would stay put, and a raster over another part would get dark edges:
        // its transparent pixels are black.
        let parts = parts.filter(|parts| {
            let zooms = |(i, part): (usize, &Part)| match part {
                Part::Shape(shape) => shape.gradient_box == Bounds::default(),
                Part::Raster(_) => i == 0,
            };
            only_moves || parts.iter().enumerate().all(zooms)
        });
        let Some(parts) = parts else {
            return self.paint_svg_raster(vector, target, bounds, window, cx);
        };
        // Like the raster, it shows only in both its viewport and the element's box (object-fit
        // cover and object-position can push it past the box): in all the pixels that touches,
        // once moved, for the edges of what fills it.
        let shown = target.intersect(&bounds);
        let shown = if only_moves {
            let offset = point(moved.translation[0], moved.translation[1]).map(|v| px(v / scale));
            let whole = |p: Point<Pixels>, round: fn(f32) -> f32| {
                p.map(|v| px(round((f32::from(v) * scale * 64.).round() / 64.) / scale))
            };
            let shown = snap(shown, scale) + offset;
            Bounds::from_corners(
                whole(shown.origin, f32::floor) - offset,
                whole(shown.bottom_right(), f32::ceil) - offset,
            )
        } else {
            shown
        };
        for part in parts.iter() {
            match part {
                Part::Shape(shape) => {
                    let start = Instant::now();
                    let mask = ContentMask { bounds: shown };
                    window.with_content_mask(Some(mask), |window| {
                        let (path, clip) = (shape.path.clone(), shape.clip.as_deref());
                        window.paint_svg_path(path, shape.color, shape.gradient_box, clip);
                    });
                    cx.global_mut::<Assets>().svg_stats.paint += start.elapsed();
                }
                Part::Raster(vector) => self.paint_svg_raster(vector, target, bounds, window, cx),
            }
        }
        cx.global_mut::<Assets>().svg_stats.gpu_draws += 1;
    }

    fn paint_svg_raster(
        &self,
        vector: &Vector,
        target: Bounds<Pixels>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let scale = window.scale_factor();
        let device = target
            .size
            .map(|l| DevicePixels((f32::from(l) * scale).round() as i32));
        if device.width.0 <= 0 || device.height.0 <= 0 {
            return;
        }
        let svg = cx.svg_renderer();
        // In cells, if the whole raster shows and its pixels are the frame's own where it lands,
        // once moved. While an SVG with a fractional size moves, that comes and goes: once in one
        // piece, it stays so, rather than being drawn again each time.
        let moved = window.element_transformation();
        let offset = point(moved.translation[0], moved.translation[1]).map(|v| px(v / scale));
        let landed = snap(target + offset, scale);
        let in_px = |v: DevicePixels| px(v.0 as f32 / scale);
        let whole = moved.is_affine()
            && moved.rotation_scale == TransformationMatrix::unit().rotation_scale
            && self.radii == Corners::default()
            && (moved.translation.iter()).all(|v| (v - v.round()).abs() < 1e-3)
            && landed == snap(target.intersect(&bounds) + offset, scale)
            && landed.size.map(|l| (f32::from(l) * scale).round() as i32) == device.map(|l| l.0)
            && device.width.0.max(device.height.0) <= MAX_SVG_RASTER_SIZE;
        let assets = cx.global_mut::<Assets>();
        if whole && !assets.has_raster(vector, device) {
            let Some(cells) = assets.cells(vector, device, &svg) else {
                return;
            };
            let start = Instant::now();
            for SvgCell { origin, image } in cells.iter() {
                let at = Bounds {
                    origin: landed.origin - offset + origin.map(in_px),
                    size: image.size(0).map(in_px),
                };
                // As below, fails only if the atlas can't allocate.
                let _ = window.paint_image(at, at, self.radii, image.clone(), 0, false);
            }
            cx.global_mut::<Assets>().svg_stats.upload += start.elapsed();
            return;
        }
        let Some(image) = assets.raster(vector, device, &svg) else {
            return;
        };
        let radii = self.radii.clamp_radii_for_quad_size(bounds.size);
        let start = Instant::now();
        // Fails only if the atlas can't allocate; the frame then lacks this image.
        let _ = window.paint_image(bounds, target, radii, image, 0, false);
        cx.global_mut::<Assets>().svg_stats.upload += start.elapsed();
    }
}

/// CSS's default `object-position`.
const CENTER: [Offset; 2] = [Offset::Fraction(0.5); 2];

/// CSS `object-fit` and `object-position`: where content of `natural` size paints in `bounds`.
fn object_fit(
    fit: ObjectFit,
    [x, y]: [Offset; 2],
    bounds: Bounds<Pixels>,
    natural: Size<f32>,
) -> Bounds<Pixels> {
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    if natural.width <= 0. || natural.height <= 0. {
        return bounds;
    }
    let contain = (w / natural.width).min(h / natural.height);
    let scaled = |scale: f32| size(px(natural.width * scale), px(natural.height * scale));
    let fitted = match fit {
        ObjectFit::Fill => bounds.size,
        ObjectFit::Contain => scaled(contain),
        ObjectFit::Cover => scaled((w / natural.width).max(h / natural.height)),
        ObjectFit::None => scaled(1.),
        ObjectFit::ScaleDown => scaled(contain.min(1.)),
    };
    // A fraction p puts the point p across the content at p across the box.
    let offset = |position: Offset, free: Pixels| match position {
        Offset::Px(v) => px(v),
        Offset::Fraction(p) => free * p,
    };
    Bounds {
        origin: point(
            bounds.origin.x + offset(x, bounds.size.width - fitted.width),
            bounds.origin.y + offset(y, bounds.size.height - fitted.height),
        ),
        size: fitted,
    }
}

/// A gradient background, painted as the element's first layer once its size is known:
/// CSS angles depend on the box (`to-br` points at the corner) and GPUI's shader distorts
/// angles and the gradient length on non-square boxes, which `GradientLayer::at` compensates.
struct GradientLayer {
    gradient: Gradient,
    radii: Corners<Pixels>,
}

impl GradientLayer {
    /// The GPUI gradient that paints like CSS on a `w`×`h` box.
    ///
    /// GPUI's shader turns angle `a` into the direction (sin a, -cos a), scales its short-side
    /// component by the aspect ratio, and spans the stops over the box's width (if the direction
    /// is mostly horizontal) or height. CSS spans them over |w·sin θ| + |h·cos θ|.
    fn at(&self, w: f32, h: f32) -> gpui::Background {
        let Gradient {
            shape,
            ref stops,
            color_space,
        } = self.gradient;
        let stops_at = |k: f32| -> Vec<_> {
            (stops.iter())
                .map(|s| linear_color_stop(s.color, 0.5 + (s.position - 0.5) * k))
                .collect()
        };
        let direction = match shape {
            GradientShape::Linear(direction) => direction,
            // Its radii are fractions of the box, whatever its size.
            GradientShape::Radial { center: [x, y] } => {
                let [rx, ry] = style::farthest_corner([x, y]);
                let stops: Vec<_> = (stops.iter())
                    .map(|s| linear_color_stop(s.color, s.position))
                    .collect();
                return radial_gradient(point(x, y), size(rx, ry), &stops).color_space(color_space);
            }
        };
        let gradient = |angle: f32, k: f32| {
            linear_gradient_stops(angle, &stops_at(k)).color_space(color_space)
        };
        if w <= 0. || h <= 0. {
            return gradient(0., 1.);
        }
        // The CSS direction, y down.
        let (mut x, y) = match direction {
            GradientDirection::Angle(deg) => {
                let r = deg.to_radians();
                (r.sin(), -r.cos())
            }
            // Perpendicular to the diagonal through the two other corners.
            GradientDirection::Corner(corner) => {
                let (right, bottom) = match corner {
                    Corner::TopRight => (true, false),
                    Corner::BottomRight => (true, true),
                    Corner::BottomLeft => (false, true),
                    Corner::TopLeft => (false, false),
                };
                (if right { h } else { -h }, if bottom { w } else { -w })
            }
        };
        // At |x| = |y| the shader's width-or-height choice is a coin toss in f32; tilt a hair.
        if w != h && (x.abs() - y.abs()).abs() < 1e-4 * x.hypot(y) {
            x += 2e-4 * x.hypot(y) * if x < 0. { -1. } else { 1. };
        }
        let angle = (h * x).atan2(-w * y).to_degrees().rem_euclid(360.);
        let extent = if x.abs() > y.abs() { w } else { h };
        let length = ((w * x).abs() + (h * y).abs()) / x.hypot(y);
        gradient(angle, length / extent)
    }
}

impl gpui::Element for GradientLayer {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (layer(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        window.note_box(bounds);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        let background = self.at(bounds.size.width.into(), bounds.size.height.into());
        let radii = self.radii.clamp_radii_for_quad_size(bounds.size);
        window.paint_quad(fill(bounds, background).corner_radii(radii));
    }
}

/// Consecutive text and span content, with CSS whitespace collapsing and text-transform.
#[derive(Default)]
struct TextBlock {
    text: String,
    /// Span styles over byte ranges of `text`, in order.
    runs: Vec<(Range<usize>, TextStyleRefinement)>,
    /// Inside a word, for `capitalize`.
    in_word: bool,
}

impl TextBlock {
    fn push(&mut self, s: &str, transform: TextTransform, collapse: WhiteSpaceCollapse) {
        for c in s.chars() {
            // CSS collapses only ASCII whitespace; NBSP and other spaces are kept.
            if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c') {
                self.in_word = false;
                match (c, collapse) {
                    ('\n', WhiteSpaceCollapse::PreserveBreaks | WhiteSpaceCollapse::Preserve) => {
                        // GPUI breaks the line here. Pre-line drops the spaces around it.
                        if collapse == WhiteSpaceCollapse::PreserveBreaks
                            && self.text.ends_with(' ')
                        {
                            self.text.pop();
                        }
                        self.text.push('\n');
                    }
                    // Tabs and carriage returns too: GPUI has no glyphs for them.
                    (_, WhiteSpaceCollapse::Preserve) => self.text.push(' '),
                    _ if !self.text.is_empty() && !self.text.ends_with([' ', '\n']) => {
                        self.text.push(' ');
                    }
                    _ => {}
                }
                continue;
            }
            let upper = match transform {
                TextTransform::Uppercase => true,
                TextTransform::Capitalize => c.is_alphanumeric() && !self.in_word,
                TextTransform::None | TextTransform::Lowercase => false,
            };
            match transform {
                _ if upper => self.text.extend(c.to_uppercase()),
                TextTransform::Lowercase => self.text.extend(c.to_lowercase()),
                _ => self.text.push(c),
            }
            self.in_word = !c.is_whitespace() && (self.in_word || c.is_alphanumeric());
        }
    }

    fn finish(mut self, probe: Option<Probe>) -> Option<AnyElement> {
        // A final line break starts no empty row, and trailing spaces hang (as in CSS). A row of
        // only preserved spaces after a break still counts.
        let end = self.text.strip_suffix('\n').unwrap_or(&self.text[..]);
        let end = end.trim_end_matches(' ').len();
        self.text.truncate(end);
        if self.text.is_empty() {
            return None;
        }
        let len = self.text.len();
        self.runs.retain_mut(|(range, _)| {
            range.end = range.end.min(len);
            range.start < range.end
        });
        Some(
            RichText {
                probe: probe.map(|probe| Probe {
                    text: Some(self.text.clone()),
                    ..probe
                }),
                text: self.text.into(),
                runs: self.runs,
                styled: None,
            }
            .into_any_element(),
        )
    }
}

/// Text with span runs. Runs refine the inherited text style, which is only known at layout.
struct RichText {
    text: SharedString,
    runs: Vec<(Range<usize>, TextStyleRefinement)>,
    styled: Option<StyledText>,
    probe: Option<Probe>,
}

impl gpui::Element for RichText {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let base = window.text_style();
        let mut styled = StyledText::new(self.text.clone());
        if !self.runs.is_empty() {
            let mut runs = Vec::with_capacity(self.runs.len() * 2 + 1);
            let mut at = 0;
            for (range, refinement) in &self.runs {
                if at < range.start {
                    runs.push(base.to_run(range.start - at));
                }
                runs.push(base.clone().refined(refinement.clone()).to_run(range.len()));
                at = range.end;
            }
            if at < self.text.len() {
                runs.push(base.to_run(self.text.len() - at));
            }
            styled = styled.with_runs(runs);
        }
        let (layout_id, ()) = styled.request_layout(None, None, window, cx);
        self.styled = Some(styled);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(styled) = &mut self.styled {
            styled.prepaint(None, None, bounds, &mut (), window, cx);
        }
        if let (Some(probe), Some(styled)) = (&self.probe, &self.styled) {
            let layout = styled.layout();
            let line_height = layout.line_height();
            let align = window.text_style().text_align;
            let mut ink: Option<Bounds<Pixels>> = None;
            let mut y = bounds.origin.y;
            for line in layout.line_layouts() {
                for row in line.rows() {
                    let width = row.width();
                    let x = match align {
                        TextAlign::Left => bounds.origin.x,
                        TextAlign::Center => bounds.center().x - width / 2.,
                        TextAlign::Right => bounds.right() - width,
                    };
                    let row = Bounds::new(point(x, y), size(width, line_height));
                    ink = Some(ink.map_or(row, |ink| ink.union(&row)));
                    y += line_height;
                }
            }
            let text_style = window.text_style();
            let mut truncated = layout.text() != self.text.as_ref();
            // A clamped block's last row runs on, cut by the block (a renderer gap): the text
            // is truncated, its lines stay in the box.
            if text_style.line_clamp.is_some()
                && ink.is_some_and(|ink| ink.size.width > bounds.size.width + px(1.))
            {
                truncated = true;
                ink = Some(bounds);
            }
            let spans_paint = self
                .runs
                .iter()
                .any(|(_, run)| run.background_color.is_some());
            // Text kept only for its width (`text-transparent` spans) isn't drawn.
            let clear = |run: &TextStyleRefinement| run.color.is_some_and(|c| c.a < 0.05);
            let clear_len: usize = (self.runs.iter())
                .filter(|(_, run)| clear(run))
                .map(|(range, _)| range.len())
                .sum();
            let color = match clear_len == self.text.len() {
                true => text_style.color.opacity(0.),
                false => text_style.color,
            };
            let mut missing = Vec::new();
            for (text, line) in layout.text().split('\n').zip(layout.line_layouts()) {
                // Glyph 0 is the font's "no such character" box, left once every font was tried.
                let glyphs = line.runs().iter().flat_map(|run| run.glyphs.iter());
                let at = glyphs.filter(|g| g.id.0 == 0).map(|g| g.index);
                let glyphs = MissingGlyph::for_text_indices(text, &[], at, |_| Default::default());
                missing.extend(glyphs.iter().map(|g| g.grapheme().to_owned()));
            }
            let lines = ink.map(|ink| Lines {
                ink,
                truncated,
                color,
                missing,
                spans_paint,
            });
            probe.record(bounds, lines, window);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(styled) = &mut self.styled {
            styled.paint(None, None, bounds, &mut (), &mut (), window, cx);
        }
    }
}

/// Sets CSS `translate`, `rotate`, `scale`, Tailwind's `rotateX()`/`rotateY()` and
/// `transform-origin` (applied in that order, about the origin), and the 3D properties
/// (`perspective`, `transform-style`, `backface-visibility`), as GPUI style properties. An
/// identity transform leaves the style untouched.
fn transform_style(style: &mut StyleRefinement, transform: Transform) {
    if transform == Transform::default() {
        return;
    }
    let length = |offset: Offset| -> DefiniteLength {
        match offset {
            Offset::Px(v) => px(v).into(),
            Offset::Fraction(f) => relative(f),
        }
    };
    style.translate.x = Some(length(transform.translate_x));
    style.translate.y = Some(length(transform.translate_y));
    style.rotate = Some(Radians(transform.rotate.to_radians()));
    style.scale.width = Some(transform.scale_x);
    style.scale.height = Some(transform.scale_y);
    style.transform_origin.x = Some(relative(transform.origin_x));
    style.transform_origin.y = Some(relative(transform.origin_y));
    style.rotate_x = Some(Radians(transform.rotate_x.to_radians()));
    style.rotate_y = Some(Radians(transform.rotate_y.to_radians()));
    style.rotate_z = Some(Radians(transform.rotate_z.to_radians()));
    style.translate_z = Some(px(transform.translate_z));
    style.perspective = transform.perspective.map(px);
    let [x, y] = transform.perspective_origin;
    style.perspective_origin.x = Some(relative(x));
    style.perspective_origin.y = Some(relative(y));
    style.transform_style = Some(match transform.preserve_3d {
        true => TransformStyle::Preserve3d,
        false => TransformStyle::Flat,
    });
    style.backface_visibility = Some(match transform.backface_hidden {
        true => BackfaceVisibility::Hidden,
        false => BackfaceVisibility::Visible,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_position_places_the_fitted_content_like_css() {
        // A 200×100 box at (10, 20).
        let bounds = Bounds {
            origin: point(px(10.), px(20.)),
            size: size(px(200.), px(100.)),
        };
        let (f, p) = (Offset::Fraction, Offset::Px);
        let cases = [
            // Cover scales a 100×100 image to 200×200: 100px overflow on y.
            (ObjectFit::Cover, CENTER, [10., -30., 200., 200.]),
            (ObjectFit::Cover, [f(0.5), f(0.)], [10., 20., 200., 200.]),
            (ObjectFit::Cover, [f(0.3), f(0.2)], [10., 0., 200., 200.]),
            // Contain keeps it 100×100: 100px spare on x.
            (ObjectFit::Contain, [f(1.), f(1.)], [110., 20., 100., 100.]),
            (ObjectFit::None, [p(5.), p(-10.)], [15., 10., 100., 100.]),
        ];
        for (fit, position, [x, y, w, h]) in cases {
            let content = object_fit(fit, position, bounds, size(100., 100.));
            let expected = Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w), px(h)),
            };
            assert_eq!(content, expected, "{fit:?} {position:?}");
        }
    }

    #[test]
    fn text_keeps_the_line_breaks_and_spaces_its_white_space_keeps() {
        use WhiteSpaceCollapse::*;
        let cases = [
            (Collapse, "Build  faster \n Ship", "Build faster Ship"),
            (
                PreserveBreaks,
                "Build  faster \n Ship",
                "Build faster\nShip",
            ),
            (Preserve, "Build  faster \n\tShip", "Build  faster \n Ship"),
        ];
        for (collapse, input, expected) in cases {
            let mut text = TextBlock::default();
            text.push(input, TextTransform::None, collapse);
            assert_eq!(text.text, expected, "{collapse:?}");
        }
    }
}
