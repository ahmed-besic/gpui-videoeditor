mod bridge;
mod js;
mod render;
mod tree;
mod style;

use std::{fs, path::Path, process::Command, time::Instant};

use anyhow::{Context as _, Result, bail};

use crate::{js::Scene, render::Renderer};

const USAGE: &str = "usage:
  gve render <scene.js> [-o out.mp4] [--workers N] [--range A..B]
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
            let out = flag("-o").map_or("out.mp4", |s| s);
            let workers: u32 = flag("--workers").map_or(Ok(1), |s| s.parse())?;
            let range = flag("--range").map(|s| parse_range(s)).transpose()?;
            render(scene, out, workers, range)
        }
        "frame" => {
            let t: f64 = flag("--t").context("frame needs --t SECONDS")?.parse()?;
            let out = flag("-o").map_or("frame.png", |s| s);
            frame(scene, t, out)
        }
        _ => bail!("{USAGE}"),
    }
}

fn parse_range(s: &str) -> Result<(u32, u32)> {
    let (a, b) = s.split_once("..").context("range must be A..B")?;
    Ok((a.parse()?, b.parse()?))
}

fn render(scene_path: &str, out: &str, workers: u32, range: Option<(u32, u32)>) -> Result<()> {
    let start = Instant::now();
    let scene = Scene::load(scene_path)?;
    let (a, b) = range.unwrap_or((0, scene.meta.total_frames()));
    if workers > 1 {
        return render_parallel(scene_path, out, workers, a, b);
    }
    let mut renderer = Renderer::new(scene)?;
    renderer.render_video(a..b, out)?;
    renderer.timings.report(start.elapsed());
    Ok(())
}

/// Splits frames `a..b` into one chunk per worker process, then joins the segments losslessly.
fn render_parallel(scene: &str, out: &str, workers: u32, a: u32, b: u32) -> Result<()> {
    let dir = format!("{out}.segments");
    fs::create_dir_all(&dir)?;
    let exe = std::env::current_exe()?;
    let chunk = (b - a).div_ceil(workers);
    let mut children = Vec::new();
    let mut list = String::new();
    for i in 0..workers {
        let (start, end) = (a + i * chunk, (a + (i + 1) * chunk).min(b));
        if start >= end {
            break;
        }
        let segment = format!("{dir}/{i:03}.mp4");
        list.push_str(&format!(
            "file '{}'\n",
            fs::canonicalize(&dir)?
                .join(format!("{i:03}.mp4"))
                .display()
        ));
        children.push(
            Command::new(&exe)
                .args([
                    "render",
                    scene,
                    "-o",
                    &segment,
                    "--range",
                    &format!("{start}..{end}"),
                ])
                .spawn()?,
        );
    }
    for mut child in children {
        let status = child.wait()?;
        if !status.success() {
            bail!("worker failed: {status}");
        }
    }
    let list_path = format!("{dir}/list.txt");
    fs::write(&list_path, list)?;
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
            &list_path,
            "-c",
            "copy",
            out,
        ])
        .status()?;
    if !status.success() {
        bail!("ffmpeg concat failed: {status}");
    }
    fs::remove_dir_all(&dir)?;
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
