use gpui::{
    AlignContent, AlignItems, BlendMode, BoxShadow, ColorFilter, ColorSpace, Display,
    FlexDirection, FontStyle, FontWeight, GridPlacement, GridTemplate, GridTemplateMinSize, Hsla,
    Length, Overflow, Position, Rgba, StyleRefinement, TextAlign, TextOverflow, TextShadow,
    UnderlineStyle, WhiteSpace, linear_color_stop, linear_gradient, point, px, relative,
};
use serde_json::{Map, Value, json};

use super::color::class_color;
use super::*;

fn classes(class: &str) -> Parsed {
    parse(class, &Map::new())
}

fn style(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => unreachable!("tests pass objects"),
    }
}

fn hex(color: Hsla) -> String {
    let Rgba { r, g, b, a } = color.into();
    let [r, g, b, a] = [r, g, b, a].map(|v| (v * 255.).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}

fn len(v: f32) -> Length {
    px(v).into()
}

#[test]
fn classes_map_to_the_whole_refinement() {
    let red = class_color("red-500").unwrap();
    let blue = class_color("blue-500/50").unwrap();
    let cases: &[(&str, fn(&mut StyleRefinement, Hsla, Hsla))] = &[
        (
            "flex flex-col items-center justify-between gap-4",
            |s, _, _| {
                s.display = Some(Display::Flex);
                s.flex_direction = Some(FlexDirection::Column);
                s.align_items = Some(AlignItems::Center);
                s.justify_content = Some(AlignContent::SpaceBetween);
                s.gap.width = Some(px(16.).into());
                s.gap.height = Some(px(16.).into());
            },
        ),
        ("absolute inset-0 -top-2 left-1/2", |s, _, _| {
            s.position = Some(Position::Absolute);
            s.inset.top = Some(len(-8.));
            s.inset.right = Some(len(0.));
            s.inset.bottom = Some(len(0.));
            s.inset.left = Some(relative(0.5).into());
        }),
        ("w-1/2 h-screen max-w-md min-h-0 size-[123px]", |s, _, _| {
            // size-* is broader than w-/h-, so the narrower classes win.
            s.size.width = Some(relative(0.5).into());
            s.size.height = Some(relative(1.).into());
            s.max_size.width = Some(len(448.));
            s.min_size.height = Some(len(0.));
        }),
        ("pt-8 p-4 mx-auto -mt-1 px-2.5", |s, _, _| {
            s.padding.top = Some(px(32.).into());
            s.padding.right = Some(px(10.).into());
            s.padding.bottom = Some(px(16.).into());
            s.padding.left = Some(px(10.).into());
            s.margin.top = Some(len(-4.));
            s.margin.right = Some(Length::Auto);
            s.margin.left = Some(Length::Auto);
        }),
        ("grid grid-cols-3 col-span-2 flex-1", |s, _, _| {
            s.display = Some(Display::Grid);
            let template = GridTemplate::Repeat {
                repeat: 3,
                min_size: GridTemplateMinSize::Zero,
            };
            s.grid_cols = Some(template);
            s.grid_location_mut().column = GridPlacement::Span(2)..GridPlacement::Span(2);
            s.flex_grow = Some(1.);
            s.flex_shrink = Some(1.);
            s.flex_basis = Some(relative(0.).into());
        }),
        (
            "rounded-tl-none rounded-full border-2 border-black/50 overflow-hidden opacity-50",
            |s, _, _| {
                s.corner_radii.top_left = Some(px(0.).into());
                for corner in [
                    &mut s.corner_radii.top_right,
                    &mut s.corner_radii.bottom_right,
                    &mut s.corner_radii.bottom_left,
                ] {
                    *corner = Some(px(9999.).into());
                }
                for edge in [
                    &mut s.border_widths.top,
                    &mut s.border_widths.right,
                    &mut s.border_widths.bottom,
                    &mut s.border_widths.left,
                ] {
                    *edge = Some(px(2.).into());
                }
                s.border_color = Some(gpui::black().opacity(0.5));
                s.overflow.x = Some(Overflow::Hidden);
                s.overflow.y = Some(Overflow::Hidden);
                s.opacity = Some(0.5);
            },
        ),
        // GPUI's blur_radius is the Gaussian sigma: half the CSS blur (50px here).
        ("shadow-black/50 shadow-2xl", |s, _, _| {
            s.box_shadow = Some(vec![BoxShadow {
                color: gpui::black().opacity(0.5),
                offset: point(px(0.), px(25.)),
                blur_radius: px(25.),
                spread_radius: px(-12.),
                inset: false,
            }]);
        }),
        (
            "to-blue-500/50 bg-linear-to-r from-red-500 from-10%",
            |s, red, blue| {
                let g = linear_gradient(
                    90.,
                    linear_color_stop(red, 0.1),
                    linear_color_stop(blue, 1.),
                );
                s.background = Some(g.color_space(ColorSpace::Oklab).into());
            },
        ),
        // A missing stop fades the other stop's color instead of going through grey. Palette
        // colors interpolate in oklab even at arbitrary angles.
        ("bg-linear-[135deg] from-red-500", |s, red, _| {
            let to = linear_color_stop(Hsla { a: 0., ..red }, 1.);
            let g = linear_gradient(135., linear_color_stop(red, 0.), to);
            s.background = Some(g.color_space(ColorSpace::Oklab).into());
        }),
        // Only legacy colors (hex/rgb/hsl) at an arbitrary angle, or /srgb, use sRGB.
        (
            "bg-linear-[30deg] from-[#ff0000] to-[rgb(0,0,255)]",
            |s, _, _| {
                let from = linear_color_stop(gpui::rgb(0xff0000), 0.);
                let g = linear_gradient(30., from, linear_color_stop(gpui::rgb(0x0000ff), 1.));
                s.background = Some(g.color_space(ColorSpace::Srgb).into());
            },
        ),
        ("bg-linear-45/srgb from-red-500", |s, red, _| {
            let to = linear_color_stop(Hsla { a: 0., ..red }, 1.);
            let g = linear_gradient(45., linear_color_stop(red, 0.), to);
            s.background = Some(g.color_space(ColorSpace::Srgb).into());
        }),
        ("bg-linear-to-r from-red-500 from-[20%]", |s, red, _| {
            let to = linear_color_stop(Hsla { a: 0., ..red }, 1.);
            let g = linear_gradient(90., linear_color_stop(red, 0.2), to);
            s.background = Some(g.color_space(ColorSpace::Oklab).into());
        }),
        ("bg-linear-to-t from-white to-transparent", |s, _, _| {
            let white = gpui::white();
            let to = linear_color_stop(Hsla { a: 0., ..white }, 1.);
            let g = linear_gradient(0., linear_color_stop(white, 0.), to);
            s.background = Some(g.color_space(ColorSpace::Oklab).into());
        }),
        // CSS paints bg-black under the gradient; GPUI has one slot, so it's composited in.
        (
            "bg-black bg-linear-to-b from-transparent to-white",
            |s, _, _| {
                let from = linear_color_stop(gpui::black(), 0.);
                let g = linear_gradient(180., from, linear_color_stop(gpui::white(), 1.));
                s.background = Some(g.color_space(ColorSpace::Oklab).into());
            },
        ),
        // Shorthands are broader than the longhands they set, whatever the order.
        (
            "grow-0 basis-1/2 flex-1 overflow-x-visible overflow-hidden",
            |s, _, _| {
                s.flex_grow = Some(0.);
                s.flex_shrink = Some(1.);
                s.flex_basis = Some(relative(0.5).into());
                s.overflow.x = Some(Overflow::Visible);
                s.overflow.y = Some(Overflow::Hidden);
            },
        ),
        // v4.1 shadow opacity replaces each layer's alpha.
        ("shadow-xl/20", |s, _, _| {
            let layer = |y: f32, blur: f32, spread: f32| BoxShadow {
                color: Hsla {
                    a: 0.2,
                    ..gpui::black()
                },
                offset: point(px(0.), px(y)),
                blur_radius: px(blur),
                spread_radius: px(spread),
                inset: false,
            };
            s.box_shadow = Some(vec![layer(20., 12.5, -5.), layer(8., 5., -6.)]);
        }),
        // Blur radii are CSS `blur()` lengths, the Gaussian's standard deviation.
        ("blur-xl backdrop-blur-[10px]", |s, _, _| {
            s.blur = Some(px(24.));
            s.backdrop_blur = Some(px(10.));
        }),
        ("blur backdrop-blur-none", |s, _, _| {
            s.blur = Some(px(8.));
            s.backdrop_blur = Some(px(0.));
        }),
        ("mix-blend-screen", |s, _, _| {
            s.blend_mode = Some(BlendMode::Screen)
        }),
        // Color filters are fractions; bare grayscale is 100%.
        (
            "brightness-75 contrast-[1.25] grayscale saturate-150",
            |s, _, _| {
                s.color_filter = Some(ColorFilter {
                    brightness: 0.75,
                    contrast: 1.25,
                    grayscale: 1.,
                    saturate: 1.5,
                });
            },
        ),
        ("grayscale-[25%]", |s, _, _| {
            s.color_filter = Some(ColorFilter {
                grayscale: 0.25,
                ..Default::default()
            });
        }),
        // A text shadow's color replaces each layer's color, and its blur is halved like a
        // box shadow's.
        ("text-shadow-lg text-shadow-red-500/50", |s, red, _| {
            let layer = |y: f32, blur: f32| TextShadow {
                color: Hsla { a: 0.5, ..red },
                offset: point(px(0.), px(y)),
                blur_radius: px(blur),
            };
            s.text.text_shadow = Some(vec![layer(1., 1.), layer(3., 1.), layer(4., 4.)]);
        }),
        ("text-shadow-[0_2px_8px_black]", |s, _, _| {
            s.text.text_shadow = Some(vec![TextShadow {
                color: gpui::black(),
                offset: point(px(0.), px(2.)),
                blur_radius: px(4.),
            }]);
        }),
    ];
    for (class, build) in cases {
        let mut expected = StyleRefinement::default();
        build(&mut expected, red, blue);
        let parsed = classes(class);
        assert_eq!(parsed.diagnostics, [], "{class}");
        assert_eq!(parsed.refinement, expected, "{class}");
    }
}

#[test]
fn text_classes_set_text_style_with_tailwind_line_heights() {
    let cases: &[(&str, fn(&mut StyleRefinement))] = &[
        ("text-xl font-bold", |s| {
            s.text.font_size = Some(px(20.).into());
            s.text.line_height = Some(relative(1.4));
            s.text.font_weight = Some(FontWeight(700.));
        }),
        // leading-* beats the size's default line height regardless of order.
        ("leading-tight text-[44px] text-8xl", |s| {
            s.text.font_size = Some(px(96.).into());
            s.text.line_height = Some(relative(1.25));
        }),
        ("text-sm/6 font-[Inter_Tight] italic text-center", |s| {
            s.text.font_size = Some(px(14.).into());
            s.text.line_height = Some(px(24.).into());
            s.text.font_family = Some("Inter Tight".into());
            s.text.font_style = Some(FontStyle::Italic);
            s.text.text_align = Some(TextAlign::Center);
        }),
        ("text-[44px]/[1.1]", |s| {
            s.text.font_size = Some(px(44.).into());
            s.text.line_height = Some(relative(1.1));
        }),
        ("text-[2rem]/tight font-[bold]", |s| {
            s.text.font_size = Some(px(32.).into());
            s.text.line_height = Some(relative(1.25));
            s.text.font_weight = Some(FontWeight(700.));
        }),
        ("tabular-nums", |s| {
            s.text.font_features = Some(gpui::FontFeatures::new([(
                gpui::FontFeatureTag::expect_valid(*b"tnum"),
                1,
            )]));
        }),
        ("text-[#ffffff]/[0.5] underline truncate", |s| {
            s.text.color = Some(gpui::rgb(0xffffff).into());
            s.text.color = s.text.color.map(|c| c.opacity(0.5));
            s.text.underline = Some(UnderlineStyle {
                thickness: px(1.),
                ..Default::default()
            });
            s.text.white_space = Some(WhiteSpace::Nowrap);
            s.text.text_overflow = Some(TextOverflow::Truncate("…".into()));
            s.overflow.x = Some(Overflow::Hidden);
            s.overflow.y = Some(Overflow::Hidden);
        }),
    ];
    for (class, build) in cases {
        let mut expected = StyleRefinement::default();
        build(&mut expected);
        let parsed = classes(class);
        assert_eq!(parsed.diagnostics, [], "{class}");
        assert_eq!(parsed.refinement, expected, "{class}");
    }
}

#[test]
fn transform_and_extra_fields_come_out_of_the_refinement() {
    let identity = Transform::default();
    let cases = [
        (
            "-translate-x-1/2 translate-y-4 -rotate-12 scale-110 -scale-x-100 origin-top-left",
            Transform {
                translate_x: Offset::Fraction(-0.5),
                translate_y: Offset::Px(16.),
                rotate: -12.,
                scale_x: -1.,
                scale_y: 1.1,
                origin_x: 0.,
                origin_y: 0.,
                ..identity
            },
        ),
        // 3D: Tailwind v4's rotate-x/y/z, translate-z, perspective and the flags.
        (
            "rotate-x-45 -rotate-y-[0.25turn] rotate-z-12 -translate-z-4 perspective-midrange \
             perspective-origin-top-left transform-3d backface-hidden",
            Transform {
                rotate_x: 45.,
                rotate_y: -90.,
                rotate_z: 12.,
                translate_z: -16.,
                perspective: Some(800.),
                perspective_origin: [0., 0.],
                preserve_3d: true,
                backface_hidden: true,
                ..identity
            },
        ),
        (
            "perspective-[650px] perspective-origin-[25%_75%] transform-flat backface-visible",
            Transform {
                perspective: Some(650.),
                perspective_origin: [0.25, 0.75],
                ..identity
            },
        ),
        ("perspective-none", identity),
        // CSS transform-origin keywords: a lone vertical keyword sets y.
        (
            "origin-[top]",
            Transform {
                origin_x: 0.5,
                origin_y: 0.,
                ..identity
            },
        ),
        (
            "origin-[top_center]",
            Transform {
                origin_x: 0.5,
                origin_y: 0.,
                ..identity
            },
        ),
        (
            "origin-[bottom]",
            Transform {
                origin_x: 0.5,
                origin_y: 1.,
                ..identity
            },
        ),
        (
            "origin-[25%_75%]",
            Transform {
                origin_x: 0.25,
                origin_y: 0.75,
                ..identity
            },
        ),
    ];
    for (class, expected) in cases {
        let p = classes(class);
        assert_eq!(p.diagnostics, [], "{class}");
        assert_eq!(p.refinement, StyleRefinement::default(), "{class}");
        assert_eq!(p.transform, expected, "{class}");
    }

    let red = class_color("red-500").unwrap();
    let blue = class_color("blue-500").unwrap();
    let hex = |hex| gpui::rgb(hex).into();
    let stop = |color, position| GradientStop { color, position };
    let linear = |direction| GradientShape::Linear(direction);
    let gradients = [
        (
            "bg-linear-to-tr from-red-500 from-10% to-blue-500",
            Gradient {
                shape: linear(GradientDirection::Corner(Corner::TopRight)),
                stops: vec![stop(red, 0.1), stop(blue, 1.)],
                color_space: ColorSpace::Oklab,
            },
        ),
        (
            "-bg-linear-45 from-[#000] to-[#fff]",
            Gradient {
                shape: linear(GradientDirection::Angle(315.)),
                stops: vec![stop(hex(0), 0.), stop(hex(0xffffff), 1.)],
                color_space: ColorSpace::Oklab,
            },
        ),
        // via-* defaults to 50%, like Tailwind's.
        (
            "bg-linear-to-r from-red-500 via-[#fff] to-blue-500 to-80%",
            Gradient {
                shape: linear(GradientDirection::Angle(90.)),
                stops: vec![stop(red, 0.), stop(hex(0xffffff), 0.5), stop(blue, 0.8)],
                color_space: ColorSpace::Oklab,
            },
        ),
        // Listed stops: unpositioned ones spread between their neighbors; legacy colors only, at
        // an arbitrary angle, interpolate in sRGB.
        (
            "bg-linear-[to_left_top,#f00,#0f0,#00f_70%,#fff]",
            Gradient {
                shape: linear(GradientDirection::Corner(Corner::TopLeft)),
                stops: vec![
                    stop(hex(0xff0000), 0.),
                    stop(hex(0x00ff00), 0.35),
                    stop(hex(0x0000ff), 0.7),
                    stop(hex(0xffffff), 1.),
                ],
                color_space: ColorSpace::Srgb,
            },
        ),
        (
            "bg-[linear-gradient(45deg,red-500_20%,blue-500_10%)]",
            Gradient {
                shape: linear(GradientDirection::Angle(45.)),
                // A stop can't come before the one ahead of it.
                stops: vec![stop(red, 0.2), stop(blue, 0.2)],
                color_space: ColorSpace::Oklab,
            },
        ),
        (
            "bg-radial-[at_25%_100%] from-red-500 to-blue-500",
            Gradient {
                shape: GradientShape::Radial { center: [0.25, 1.] },
                stops: vec![stop(red, 0.), stop(blue, 1.)],
                color_space: ColorSpace::Oklab,
            },
        ),
    ];
    for (class, expected) in gradients {
        let p = classes(class);
        assert_eq!(p.diagnostics, [], "{class}");
        assert_eq!(p.gradient, Some(expected), "{class}");
    }

    let p = classes("tracking-wide uppercase object-cover");
    assert_eq!(p.diagnostics, []);
    assert_eq!(p.letter_spacing, Some(LetterSpacing::Em(0.025)));
    assert_eq!(p.text_transform, Some(TextTransform::Uppercase));
    assert_eq!(p.object_fit, Some(ObjectFit::Cover));
}

#[test]
fn whitespace_pre_classes_wrap_and_keep_line_breaks() {
    use WhiteSpace::{Balance, Normal};
    use WhiteSpaceCollapse::{Collapse, Preserve, PreserveBreaks};
    let cases = [
        ("whitespace-pre-line", Normal, PreserveBreaks),
        ("whitespace-pre-wrap", Normal, Preserve),
        // An inner block can go back to collapsing.
        ("whitespace-pre-line whitespace-normal", Normal, Collapse),
        // Balancing survives, whichever class comes first.
        ("text-balance whitespace-pre-line", Balance, PreserveBreaks),
        ("whitespace-pre-line text-balance", Balance, PreserveBreaks),
    ];
    for (class, wrap, collapse) in cases {
        let p = classes(class);
        assert_eq!(p.diagnostics, [], "{class}");
        assert_eq!(p.refinement.text.white_space, Some(wrap), "{class}");
        assert_eq!(p.white_space_collapse, Some(collapse), "{class}");
    }
}

#[test]
fn object_position_takes_tailwind_keywords_and_css_positions() {
    use Offset::{Fraction as F, Px};
    let cases = [
        ("object-top", json!({}), [F(0.5), F(0.)]),
        ("object-bottom-left", json!({}), [F(0.), F(1.)]),
        // v3 order, still in v4.
        ("object-right-top", json!({}), [F(1.), F(0.)]),
        ("object-[30%_20%]", json!({}), [F(0.3), F(0.2)]),
        ("object-[bottom_10px]", json!({}), [Px(10.), F(1.)]),
        // The style object wins, so the position can change every frame.
        (
            "object-top",
            json!({ "objectPosition": "25% 75%" }),
            [F(0.25), F(0.75)],
        ),
    ];
    for (class, object, expected) in cases {
        let p = parse(class, &style(object.clone()));
        assert_eq!(p.diagnostics, [], "{class} {object}");
        assert_eq!(p.object_position, Some(expected), "{class} {object}");
    }
}

#[test]
fn colors_match_tailwind_v4_and_css_syntax() {
    let cases = [
        // oklch palette → the sRGB hex Tailwind v4 publishes.
        ("red-500", "#fb2c36ff"),
        ("blue-500", "#2b7fffff"),
        ("slate-500", "#62748eff"),
        ("emerald-500", "#00bc7dff"),
        ("zinc-950", "#09090bff"),
        ("black/50", "#00000080"),
        ("transparent", "#00000000"),
        ("[#0b0b0d]", "#0b0b0dff"),
        ("[#f00a]", "#ff0000aa"),
        ("[rgba(255,0,0,0.5)]", "#ff000080"),
        ("[rgb(0_128_255_/_25%)]/50", "#0080ff20"),
        ("[hsl(0,100%,50%)]", "#ff0000ff"),
        ("[oklch(63.7%_0.237_25.331)]", "#fb2c36ff"),
    ];
    for (value, expected) in cases {
        assert_eq!(
            class_color(value).map(hex),
            Ok(expected.to_string()),
            "{value}"
        );
    }
}

#[test]
fn style_object_overrides_classes() {
    let p = parse(
        "opacity-50 p-4 text-red-500 rotate-12 leading-loose saturate-50 brightness-150 \
         mix-blend-screen",
        &style(json!({
            "paddingTop": 10,
            "padding": "2rem",
            "opacity": 0.8,
            "color": "#fff",
            "rotate": "0.25turn",
            "x": "50%",
            "y": -20,
            "lineHeight": 1.2,
            "letterSpacing": "0.05em",
            "boxShadow": "0 10px 30px rgba(0,0,0,0.5), inset 0 1px 0 #ffffff",
            "blur": 3.5,
            "backdropBlur": "12px",
            "brightness": 0.5,
            "grayscale": "100%",
            "textShadow": "0 1px 4px #000, 2px 2px #f00",
            "rotateX": 30,
            "rotateY": "-0.5turn",
            "translateZ": "2rem",
            "perspective": 900,
            "perspectiveOrigin": "top left",
            "backfaceVisibility": "hidden",
            "mixBlendMode": "multiply",
        })),
    );
    assert_eq!(p.diagnostics, []);
    let s = &p.refinement;
    assert_eq!(s.opacity, Some(0.8));
    assert_eq!(s.padding.top, Some(px(10.).into()));
    assert_eq!(s.padding.left, Some(px(32.).into()));
    assert_eq!(s.text.color.map(hex).as_deref(), Some("#ffffffff"));
    assert_eq!(s.text.line_height, Some(relative(1.2)));
    assert_eq!(p.transform.rotate, 90.);
    assert_eq!(p.transform.translate_x, Offset::Fraction(0.5));
    assert_eq!(p.transform.translate_y, Offset::Px(-20.));
    assert_eq!(
        (
            p.transform.rotate_x,
            p.transform.rotate_y,
            p.transform.translate_z
        ),
        (30., -180., 32.)
    );
    assert_eq!(p.transform.perspective, Some(900.));
    assert_eq!(p.transform.perspective_origin, [0., 0.]);
    assert!(p.transform.backface_hidden);
    assert_eq!(p.letter_spacing, Some(LetterSpacing::Em(0.05)));
    let shadows = s.box_shadow.as_ref().unwrap();
    assert_eq!(shadows.len(), 2);
    // A 30px CSS blur is a 15px GPUI sigma.
    assert_eq!((shadows[0].blur_radius, shadows[1].inset), (px(15.), true));
    assert_eq!((s.blur, s.backdrop_blur), (Some(px(3.5)), Some(px(12.))));
    // Filter keys override their class one by one.
    let filter = ColorFilter {
        brightness: 0.5,
        grayscale: 1.,
        saturate: 0.5,
        ..Default::default()
    };
    assert_eq!(s.color_filter, Some(filter));
    assert_eq!(s.blend_mode, Some(BlendMode::Multiply));
    let text_shadows = s.text.text_shadow.as_ref().unwrap();
    assert_eq!(
        text_shadows
            .iter()
            .map(|t| (t.offset, t.blur_radius))
            .collect::<Vec<_>>(),
        [
            (point(px(0.), px(1.)), px(2.)),
            (point(px(2.), px(2.)), px(0.))
        ]
    );
}

#[test]
fn corner_radii_follow_css_shorthand_and_longhands() {
    let corners = |p: Parsed| {
        let c = p.refinement.corner_radii;
        assert_eq!(p.diagnostics, []);
        [c.top_left, c.top_right, c.bottom_right, c.bottom_left]
            .map(|r| r.map(|r| r.to_pixels(px(16.)).as_f32()))
    };
    let style_cases = [
        (
            json!({ "borderRadius": "4px 8px 12px 1rem" }),
            [4., 8., 12., 16.],
        ),
        (json!({ "borderRadius": "4px 8px" }), [4., 8., 4., 8.]),
        (json!({ "borderRadius": "4px 8px 12px" }), [4., 8., 12., 8.]),
        // A longhand beats the shorthand whatever the order.
        (
            json!({ "borderTopLeftRadius": 0, "borderRadius": 10 }),
            [0., 10., 10., 10.],
        ),
    ];
    for (value, expected) in style_cases {
        assert_eq!(
            corners(parse("", &style(value.clone()))),
            expected.map(Some),
            "{value}"
        );
    }
    assert_eq!(
        corners(classes("rounded-s-lg rounded-ee-[3px]")),
        [Some(8.), None, Some(3.), Some(8.)]
    );
    // Too many values, or one bad value, drop the whole declaration.
    for bad in ["1px 2px 3px 4px 5px", "8px foo"] {
        let p = parse("", &style(json!({ "borderRadius": bad })));
        assert_eq!(p.diagnostics.len(), 1, "{bad}");
        assert_eq!(p.refinement.corner_radii.top_left, None, "{bad}");
    }
}

#[test]
fn unsupported_input_explains_itself() {
    let cases: &[(&str, Value, &str, &str)] = &[
        (
            "hover:bg-red-500",
            json!({}),
            "hover:bg-red-500",
            "don't apply in video",
        ),
        ("md:flex", json!({}), "md:flex", "variants"),
        ("p--4", json!({}), "p--4", "double dash"),
        ("w--1/2", json!({}), "w--1/2", "double dash"),
        ("font-[bolder]", json!({}), "font-[bolder]", "ambiguous"),
        ("z-1.5", json!({}), "z-1.5", "whole number"),
        ("space-x-4", json!({}), "space-x-4", "gap"),
        (
            "mix-blend-overlay",
            json!({}),
            "mix-blend-overlay",
            "mix-blend-screen",
        ),
        (
            "bg-linear-[90deg,#000,#111,#222,#333,#444]",
            json!({}),
            "bg-linear-[90deg,#000,#111,#222,#333,#444]",
            "2 to 4 stops",
        ),
        (
            "bg-radial-[circle_at_center]",
            json!({}),
            "bg-radial-[circle_at_center]",
            "default ellipse",
        ),
        (
            "itmes-center",
            json!({}),
            "itmes-center",
            "did you mean items-center",
        ),
        (
            "bg-gren-500",
            json!({}),
            "bg-gren-500",
            "did you mean green-500",
        ),
        ("-p-4", json!({}), "-p-4", "can't be negative"),
        ("w-banana", json!({}), "w-banana", "spacing number"),
        ("animate-spin", json!({}), "animate-spin", "animate with t"),
        ("border", json!({}), "border", "border-<color>"),
        (
            "backdrop-saturate-150",
            json!({}),
            "backdrop-saturate-150",
            "blur",
        ),
        (
            "text-shadow-sky-300",
            json!({}),
            "text-shadow-sky-300",
            "text-shadow-lg",
        ),
        ("blur-[2em]", json!({}), "blur-[2em]", "[10px]"),
        ("scale-z-50", json!({}), "scale-z-50", "translate-z"),
        ("perspective-far", json!({}), "perspective-far", "midrange"),
        ("translate-z-1/2", json!({}), "translate-z-1/2", "px or rem"),
        ("object-middle", json!({}), "object-middle", "[30%_20%]"),
        (
            "grid-cols-[120px_banana]",
            json!({}),
            "grid-cols-[120px_banana]",
            "[320px_1fr]",
        ),
        (
            "grid-rows-[]",
            json!({}),
            "grid-rows-[]",
            "px, %, fr or auto",
        ),
        (
            "",
            json!({ "backfaceVisibility": "none" }),
            "style.backfaceVisibility: \"none\"",
            "hidden",
        ),
        (
            "",
            json!({ "filter": "blur(4px)" }),
            "style.filter: \"blur(4px)\"",
            "saturate keys",
        ),
        (
            "",
            json!({ "textAlign": "center" }),
            "style.textAlign: \"center\"",
            "text-center",
        ),
        (
            "",
            json!({ "textShadow": "0 0 2px 4px #f00" }),
            "style.textShadow: \"0 0 2px 4px #f00\"",
            "spread",
        ),
        (
            "",
            json!({ "zIndex": 1.5 }),
            "style.zIndex: 1.5",
            "whole number",
        ),
        (
            "",
            json!({ "fontsize": 20 }),
            "style.fontsize: 20",
            "did you mean fontSize",
        ),
        (
            "",
            json!({ "fontSize": true }),
            "style.fontSize: true",
            "expected a number",
        ),
    ];
    for (class, object, input, hint) in cases {
        let p = parse(class, &style(object.clone()));
        let [d] = p.diagnostics.as_slice() else {
            panic!(
                "{class} {object}: expected one diagnostic, got {:?}",
                p.diagnostics
            );
        };
        assert_eq!(d.input, *input);
        assert!(d.message.contains(hint), "{input}: {}", d.message);
    }
}

#[test]
fn garbage_never_panics_and_is_reported() {
    for class in [
        "-", "[", "w-[", "bg-[#]", "text-/", "p-nan", "w-1/0", "from-", ":", "🎬", "bg-[rgb(",
        "text-[", "-[x]",
    ] {
        let p = classes(class);
        assert!(!p.diagnostics.is_empty(), "{class}");
    }
    assert_eq!(classes("  \n ").diagnostics, []);
}

#[test]
fn inline_level_display_classes_are_flagged() {
    for (class, display, inline) in [
        ("inline-flex", Display::Flex, true),
        ("inline-grid", Display::Grid, true),
        ("inline-block", Display::Block, true),
        ("flex", Display::Flex, false),
        ("inline-flex flex", Display::Flex, false),
    ] {
        let parsed = classes(class);
        assert_eq!(
            (parsed.refinement.display, parsed.inline),
            (Some(display), inline),
            "{class}"
        );
    }
}
