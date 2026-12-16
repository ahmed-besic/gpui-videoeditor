//! Golden frames: `gve frame tests/golden/<name>.tsx --t 0` must match `<name>.png` within a small
//! per-channel tolerance (other Vulkan drivers antialias slightly differently). On a mismatch the
//! actual frame is written to `<name>.actual.png`. `GVE_UPDATE_GOLDEN=1` rewrites the goldens;
//! look at every one you commit.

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
    let output = Command::new(env!("CARGO_BIN_EXE_gve"))
        .arg("frame")
        .arg(dir().join(format!("{name}.tsx")))
        .args(["--t", "0", "-o"])
        .arg(out)
        .output()
        .expect("running gve");
    let stderr = String::from_utf8_lossy(&output.stderr);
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
    let expected_path = dir().join(format!("{name}.png"));
    let actual_path = dir().join(format!("{name}.actual.png"));
    let actual = render(name, &actual_path);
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

#[test]
fn same_frame_renders_byte_identical() {
    let out = std::env::temp_dir().join(format!("gve-determinism-{}.png", std::process::id()));
    let first = render("media", &out);
    let second = render("media", &out);
    std::fs::remove_file(&out).unwrap();
    assert!(first == second, "two renders of the same frame differ");
}
