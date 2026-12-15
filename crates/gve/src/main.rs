mod assets;
mod bridge;
mod js;
#[allow(dead_code, unused_imports)] // Until render.rs and the bridge use it.
mod media;
mod render;
mod tree;
mod style;

use std::{path::Path, time::Instant};

use anyhow::{Context as _, Result, bail};

use crate::{
    js::Scene,
    render::{OutputFormat, Quality, RenderConfig, Renderer},
};

const USAGE: &str = "usage:
  gve render <scene.js> [-o out.mp4] [--range A..B] [--quality draft|standard|high|lossless] [--format mp4|raw]
  gve frame <scene.js> --t SECONDS [-o out.png]";

/// GPUI font-rendering env vars that alter glyph rasterization pixels.
const FONT_RENDERING_ENV_VARS: &[&str] = &[
    "GPUI_FONTS_GAMMA",
    "GPUI_FONTS_GRAYSCALE_ENHANCED_CONTRAST",
    "GPUI_FONTS_SUBPIXEL_ENHANCED_CONTRAST",
];

fn main() -> Result<()> {
    // Clear font-rendering overrides before GPUI initializes so output pixels are deterministic.
    for var in FONT_RENDERING_ENV_VARS {
        // SAFETY: called on the main thread before spawning any threads.
        unsafe {
            std::env::remove_var(var);
        }
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    let (command, scene, flags) = match args.as_slice() {
        [command, scene, flags @ ..] => (command.as_str(), scene.as_str(), flags),
        _ => bail!("{USAGE}"),
    };
    let flag = |name: &str| {
        flags
            .iter()
            .position(|a| a == name)
            .and_then(|i| flags.get(i + 1))
    };
    match command {
        "render" => {
            let format = flag("--format")
                .map(|s| OutputFormat::parse(s))
                .transpose()?
                .unwrap_or(OutputFormat::Mp4);
            let quality = flag("--quality")
                .map(|s| Quality::parse(s))
                .transpose()?
                .unwrap_or(Quality::Standard);
            let default_out = match format {
                OutputFormat::Mp4 => "out.mp4",
                OutputFormat::Raw => "out.bgra",
            };
            let out = flag("-o").map_or(default_out, |s| s.as_str());
            let range = flag("--range").map(|s| parse_range(s)).transpose()?;

            let config = RenderConfig { quality, format };
            render_cmd(scene, out, range, config)
        }
        "frame" => {
            let t: f64 = flag("--t").context("frame needs --t SECONDS")?.parse()?;
            let out = flag("-o").map_or("frame.png", |s| s.as_str());
            frame(scene, t, out)
        }
        _ => bail!("{USAGE}"),
    }
}

fn parse_range(s: &str) -> Result<(u32, u32)> {
    let (a, b) = s.split_once("..").context("range must be A..B")?;
    Ok((a.parse()?, b.parse()?))
}

fn render_cmd(
    scene_path: &str,
    out: &str,
    range: Option<(u32, u32)>,
    config: RenderConfig,
) -> Result<()> {
    let start = Instant::now();
    let timings = render::render_video(scene_path, range, out, config)?;
    timings.report(start.elapsed());
    Ok(())
}

fn frame(scene_path: &str, t: f64, out: &str) -> Result<()> {
    let scene = Scene::load(scene_path)?;
    let mut renderer = Renderer::new(scene.meta, render::project_dir(scene_path))?;
    let image = renderer.render_frame(scene.frame(t)?)?;
    let size = image.size();
    let rgba =
        image::RgbaImage::from_raw_bgra(size.width.into(), size.height.into(), image.into_bytes())
            .context("converting frame to RGBA")?;
    rgba.save(Path::new(out))?;
    Ok(())
}
