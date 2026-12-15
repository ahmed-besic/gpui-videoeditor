mod bridge;
mod js;
mod render;

use std::{path::Path, time::Instant};

use anyhow::{Context as _, Result, bail};

use crate::{
    js::Scene,
    render::{OutputFormat, PixelPipe, Quality, RenderConfig, Renderer},
};

const USAGE: &str = "usage:
  gve render <scene.js> [-o out.mp4] [--workers N] [--range A..B] [--quality draft|standard|high|lossless] [--format mp4|raw]
  gve frame <scene.js> --t SECONDS [-o out.png]";

fn main() -> Result<()> {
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
            let default_workers = std::thread::available_parallelism()
                .map(|n| (n.get() as u32).saturating_sub(2).clamp(1, 3))
                .unwrap_or(1);
            let workers: u32 = flag("--workers").map_or(Ok(default_workers), |s| s.parse())?;
            let range = flag("--range").map(|s| parse_range(s)).transpose()?;

            // When running multiple in-process isolated llvmpipe renderers, run each
            // rasterizer inline on its worker thread (LP_NUM_THREADS=0) unless the caller
            // explicitly configured LP_NUM_THREADS, avoiding N*cores thread oversubscription.
            if workers > 1 && std::env::var_os("LP_NUM_THREADS").is_none() {
                // SAFETY: called on the main thread in `main()` before spawning any threads.
                unsafe {
                    std::env::set_var("LP_NUM_THREADS", "0");
                }
            }

            let pixel_pipe = match std::env::var("GVE_PIPE").as_deref() {
                Ok("bgra") => PixelPipe::Bgra,
                _ => PixelPipe::Yuv420p,
            };
            let pipelined_readback = std::env::var("GVE_PIPELINE").as_deref() != Ok("0");
            let x264_threads = std::env::var("GVE_X264_THREADS")
                .ok()
                .and_then(|s| s.parse().ok());

            let config = RenderConfig {
                quality,
                format,
                workers,
                pixel_pipe,
                pipelined_readback,
                x264_threads,
            };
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
    let timings = render::render_video(scene_path, range.map(|(a, b)| a..b), out, config)?;
    timings.report(start.elapsed());
    Ok(())
}

fn frame(scene_path: &str, t: f64, out: &str) -> Result<()> {
    let scene = Scene::load(scene_path)?;
    let mut renderer = Renderer::new(scene)?;
    let image = renderer.render_frame(t)?;
    let size = image.size();
    let rgba =
        image::RgbaImage::from_raw_bgra(size.width.into(), size.height.into(), image.into_bytes())
            .context("converting frame to RGBA")?;
    rgba.save(Path::new(out))?;
    Ok(())
}
