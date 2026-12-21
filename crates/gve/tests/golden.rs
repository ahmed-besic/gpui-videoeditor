//! Golden frames: `gve frame tests/golden/<name>.tsx --t 0` (or a bench scene at its time) must
//! match `<name>.png` within a small per-channel tolerance (other Vulkan drivers antialias slightly differently). On a mismatch the
//! actual frame is written to `<name>.actual.png`. `GVE_UPDATE_GOLDEN=1` rewrites the goldens;
//! look at every one you commit.
//!
//! SVGs draw as resvg rasters here (`GVE_SVG_GPU=0`) unless a test forces GPU paths, so the
//! goldens don't depend on the machine's GPU (#82).

use std::{
    path::{Path, PathBuf},
    process::Command,
};

const TOLERANCE: u8 = 2;

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

/// Renders `<name>.tsx` at t=0 to `out` and returns the PNG's bytes.
fn render(name: &str, out: &Path) -> Vec<u8> {
    render_at(&dir().join(format!("{name}.tsx")), "0", out)
}

fn render_at(scene: &Path, t: &str, out: &Path) -> Vec<u8> {
    render_route(scene, t, out, "0")
}

/// `gve frame` with `GVE_SVG_GPU` set to `svg_gpu`.
fn render_route(scene: &Path, t: &str, out: &Path, svg_gpu: &str) -> Vec<u8> {
    let output = Command::new(env!("CARGO_BIN_EXE_gve"))
        .env("GVE_SVG_GPU", svg_gpu)
        .arg("frame")
        .arg(scene)
        .args(["--t", t, "-o"])
        .arg(out)
        .output()
        .expect("running gve");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let name = scene.display();
    assert!(
        output.status.success(),
        "gve frame {name} failed:\n{stderr}"
    );
    // Goldens are clean scenes: any style diagnostic means the scene or the bridge regressed.
    assert!(
        !stderr.contains("warning:"),
        "{name} printed diagnostics:\n{stderr}"
    );
    std::fs::read(out).expect("reading the rendered frame")
}

fn check(name: &str) {
    check_at(&dir().join(format!("{name}.tsx")), "0", name);
}

/// Checks `scene` at `t` against the golden `<name>.png`.
fn check_at(scene: &Path, t: &str, name: &str) {
    check_route(scene, t, name, "0");
}

fn check_route(scene: &Path, t: &str, name: &str, svg_gpu: &str) {
    let expected_path = dir().join(format!("{name}.png"));
    let actual_path = dir().join(format!("{name}.actual.png"));
    let actual = render_route(scene, t, &actual_path, svg_gpu);
    if std::env::var_os("GVE_UPDATE_GOLDEN").is_some() {
        std::fs::rename(&actual_path, &expected_path).unwrap();
        return;
    }
    let expected = image::open(&expected_path)
        .expect("reading the golden")
        .into_rgba8();
    let actual_image = image::load_from_memory(&actual).unwrap().into_rgba8();
    assert_eq!(
        expected.dimensions(),
        actual_image.dimensions(),
        "{name}: size changed"
    );
    let worst = expected
        .as_raw()
        .iter()
        .zip(actual_image.as_raw())
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    assert!(
        worst <= TOLERANCE,
        "{name}: a channel differs by {worst} (> {TOLERANCE}); see {}",
        actual_path.display()
    );
    std::fs::remove_file(&actual_path).unwrap();
}

#[test]
fn layout_and_text_runs() {
    check("layout_text");
}

#[test]
fn images_svg_and_object_fit() {
    check("media");
}

#[test]
fn gradients_borders_shadows_and_radii() {
    check("box_effects");
}

#[test]
fn multi_stop_and_radial_gradients_and_corner_radii() {
    check("gradients");
}

/// Pixels of `gradients.tsx` against CSS's formulas, within the shader's dither.
#[test]
fn gradients_and_corner_radii_paint_like_css() {
    let out = std::env::temp_dir().join(format!("gve-gradients-{}.png", std::process::id()));
    let frame = image::load_from_memory(&render("gradients", &out))
        .unwrap()
        .into_rgb8();
    std::fs::remove_file(&out).unwrap();
    // Where a pixel's center is along a box: (x + 0.5 - left) / width.
    let along = |x: u32, left: f32, width: f32| (x as f32 + 0.5 - left) / width;
    let mut expected: Vec<((u32, u32), [f32; 3])> = Vec::new();
    // Red, green, blue in sRGB, the green at 50%.
    for x in [40, 84, 160, 235, 290] {
        let t = along(x, 10., 300.);
        let rgb = match t < 0.5 {
            true => [1. - 2. * t, 2. * t, 0.],
            false => [0., 2. - 2. * t, 2. * t - 1.],
        };
        expected.push(((x, 20), rgb));
    }
    // White to black around (25%, 25%) of a 200×100 box at (10, 40): the ellipse through the
    // farthest corner with the closest sides' 2:1 ratio has radii 150√2 and 75√2.
    for (x, y) in [(60, 65), (120, 65), (60, 110), (150, 120), (200, 138)] {
        let dx = (x as f32 + 0.5 - 60.) / (150. * 2f32.sqrt());
        let dy = (y as f32 + 0.5 - 65.) / (75. * 2f32.sqrt());
        expected.push(((x, y), [(1. - dx.hypot(dy)).max(0.); 3]));
    }
    // Transparent, red, transparent over white: CSS interpolates premultiplied, so it's red at
    // partial alpha (pink), never darkened toward black.
    for x in [232, 242, 265, 288] {
        let t = along(x, 220., 90.);
        let alpha = 1. - (2. * t - 1.).abs();
        expected.push(((x, 50), [1., 1. - alpha, 1. - alpha]));
    }
    // borderRadius "30px 0 0 0": only the top-left corner is round.
    expected.extend([
        ((221, 71), [1.; 3]),
        ((278, 71), [0.; 3]),
        ((221, 128), [0.; 3]),
    ]);

    for ((x, y), rgb) in expected {
        let actual = frame.get_pixel(x, y).0;
        let want = rgb.map(|c| c * 255.);
        assert!(
            (actual.iter().zip(want)).all(|(a, w)| (f32::from(*a) - w).abs() <= 3.),
            "({x}, {y}): {actual:?}, CSS draws {want:?}"
        );
    }
}

#[test]
fn fonts_and_text_transform() {
    check("fonts");
}

#[test]
fn block_flow_inline_boxes_and_svg_inheritance() {
    check("flow");
}

#[test]
fn transforms_and_letter_spacing() {
    check("transforms");
}

#[test]
fn backdrop_blur_element_blur_and_text_shadows() {
    check("blur");
}

#[test]
fn perspective_flips_cubes_and_glass() {
    check("perspective");
}

/// Both variants of the SVG bench (bench/svg) at 1.4 s: one highlight band passes under both opaque
/// faces (any bleed shows on them), another is cut by its panel's edge, and the logo's reveal clip
/// (x ≈ 205) cuts through the middle bar where it's full height (x 194–214), so a clip off by 2 px
/// fails.
#[test]
fn svg_bench_glass_panels() {
    let bench = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/svg");
    for variant in ["transformed", "rewritten"] {
        let scene = bench.join(format!("{variant}.tsx"));
        check_at(&scene, "1.4", &format!("svg_bench_{variant}"));
    }
}

/// SVGs forced onto GPU paths: the bench at 1.4 s and the cases in svg_paths.tsx. `rewritten`
/// clips its five-shape logo, so it stays on resvg and matches its resvg golden.
#[test]
fn svg_as_gpu_paths() {
    let bench = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/svg");
    check_route(&bench.join("transformed.tsx"), "1.4", "svg_bench_transformed_paths", "1");
    check_route(&bench.join("rewritten.tsx"), "1.4", "svg_bench_rewritten", "1");
    check_route(&dir().join("svg_paths.tsx"), "0", "svg_paths", "1");
}

#[test]
fn screen_and_multiply_blend_modes() {
    check("blend");
}

#[test]
fn same_frame_renders_byte_identical() {
    let out = std::env::temp_dir().join(format!("gve-determinism-{}.png", std::process::id()));
    for (name, svg_gpu) in [("media", "0"), ("svg_paths", "1")] {
        let scene = dir().join(format!("{name}.tsx"));
        let first = render_route(&scene, "0", &out, svg_gpu);
        let second = render_route(&scene, "0", &out, svg_gpu);
        assert!(first == second, "two renders of {name} differ");
    }
    std::fs::remove_file(&out).unwrap();
}
