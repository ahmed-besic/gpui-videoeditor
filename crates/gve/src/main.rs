mod assets;
mod bridge;
mod check;
mod inspect;
mod js;
mod media;
mod notes;
mod render;
mod scaffold;
mod sheet;
mod studio;
mod style;
mod svg_gpu;
mod tree;
mod update;
mod watched;

use std::{
    io::{self, Write as _},
    path::Path,
    process::ExitCode,
    time::Instant,
};

use anyhow::{Context as _, Result, bail, ensure};
use gpui::BgraImage;
use gpui_renderer_wgpu::WgpuHeadlessRenderer;
use serde_json::json;

use crate::{
    js::Scene,
    render::{BlurFlags, Encoder, MotionBlur, OutputFormat, Quality, RenderConfig, Renderer},
};

const USAGE: &str = "usage:
  gve new [dir] [--template blank|explainer|vertical-short|product-launch|data-story|math]
          (dir must be new or empty; default: the current folder)
  gve types [-o gve.d.ts]
  gve check <scene.tsx>
  gve frame <scene.tsx> --t SECONDS [-o frame.png] [--scale 0.5] [--transparent]
            [--motion-blur [S]] [--shutter DEG]
  gve sheet <scene.tsx> [--every 1s | --at 0,1.5,3] [--cols N] [--width PX] [-o sheet.png]
  gve inspect <scene.tsx> --t SECONDS
  gve render <scene.tsx> [-o out.mp4] [--range A..B | --range 2s..4s]
             [--quality draft|standard|high|lossless] [--preset slow] [--encoder cpu|gpu]
             [--format mp4|mov-prores4444|webm-vp9-alpha|png-seq|gif|raw]
             [--motion-blur [S]] [--shutter DEG]
  gve probe <media | scene.tsx>
  gve studio <scene.tsx> [--at SECONDS]
  gve update
  gve --version

  Every command takes --json for machine-readable output on stdout, and --help.
  --range takes frame numbers, or seconds with a unit (2s..4s: frames from 2 s up to 4 s).
  --quality draft is a quick look at the whole video: 540p, at most 30 fps, no motion blur. The
  others set mp4's x264 settings; --preset (an x264 preset: ultrafast…veryslow, placebo) overrides
  the quality's preset (veryfast), slower for smaller files at the same quality.
  An Intel GPU encodes mp4s itself on Linux if it can (drafts and --preset use x264); --encoder
  cpu always uses x264, --encoder gpu also tries NVIDIA's and AMD's encoders, and drafts.
  mov-prores4444, webm-vp9-alpha, png-seq and gif have alpha: what the scene doesn't paint is
  transparent. Each writes its own extension (.mov, .webm, .gif); png-seq's -o is a pattern
  (out-%05d.png) numbered by frame.
  frame --transparent does the same for the PNG.
  --motion-blur averages S subframes (default 8) over the shutter, which opens at each frame's
  time for DEG/360 of a frame (default 180). Either flag turns it on and overrides the scene's
  meta.motionBlur; --motion-blur 1 turns it off.
  studio opens paused --at SECONDS in (default 0; past the end, on the last frame).";

/// Per command, what `gve help <command>` prints under its usage lines: what it does, each flag
/// its `parse` call takes, and the notes that apply to it.
const HELP: &[(&str, &str)] = &[
    (
        "new",
        "  Creates a video project: scene.tsx, the agent guide (AGENTS.md, REFERENCE.md) and gve.d.ts.
  Updates gve first if there's a newer release; GVE_NO_UPDATE=1 turns that off.

  --template NAME     the project to start from (default: blank)
  --json              print the folder, template and files written as JSON",
    ),
    (
        "types",
        "  Writes the TypeScript declarations of gve and gve/kit, e.g. after updating gve.

  -o FILE             where to write them (default: gve.d.ts)
  --json              print the path written as JSON",
    ),
    (
        "check",
        "  Lays out frames across the video and reports each problem once: what, where and how to fix it.

  --json              print the report as JSON

  Exits 1 if there are errors; warnings and notes don't fail it.",
    ),
    (
        "frame",
        "  Renders one frame to a PNG.

  --t SECONDS         the frame's time (required)
  -o FILE             the PNG to write (default: frame.png)
  --scale F           size of the PNG relative to the video's, up to 4 (default: 1)
  --transparent       keep what the scene doesn't paint transparent
  --motion-blur [S]   average S subframes, 1 to 64 (default: 8); 1 turns motion blur off
  --shutter DEG       how long the shutter is open: DEG/360 of a frame (default: 180)
  --json              print the path, time and size as JSON

  Either motion blur flag turns it on; a value you leave out is the scene's meta.motionBlur's,
  or the default.",
    ),
    (
        "sheet",
        "  Renders many frames into one PNG, each labelled with its time and active sequences.

  --every SECONDS     a tile every SECONDS, from 0
  --at T,T,…          a tile at each of these times, in seconds
  --cols N            tiles per row (default: chosen to fit the tiles)
  --width PX          each tile's width, not the sheet's; at most the video's (default: longer side 480)
  -o FILE             the PNG to write (default: sheet.png)
  --json              print the path and each tile's time, sequences and error as JSON

  Without a time flag: about 12 tiles over the whole video, plus each top-level sequence's start.
  Exits 1 if a tile's frame fails; the sheet is still written.",
    ),
    (
        "inspect",
        "  Prints the laid-out boxes at a time: x,y w×h in video px after transforms, and what's wrong.

  --t SECONDS         the time to lay out (required)
  --json              print the boxes as JSON",
    ),
    (
        "render",
        "  Renders the video.

  -o FILE             the file to write (default: out.mp4, or out with the format's extension)
  --range A..B        only frames A up to, not including, B; with a unit, seconds (2s..4s)
  --quality Q         draft: a quick look at the whole video, laid out the same but 540p, at most
                      30 fps (20 without a GPU) and without motion blur; or mp4's x264 settings:
                      standard (default), high or lossless
  --preset NAME       mp4's x264 preset (ultrafast…veryslow, placebo) instead of the quality's;
                      slower makes a smaller file at the same quality
  --encoder cpu|gpu   who encodes an mp4: x264, or the GPU if it can (default: Intel GPUs on
                      Linux, except drafts; x264 elsewhere)
  --format NAME       the output format (default: mp4)
  --motion-blur [S]   average S subframes, 1 to 64 (default: 8); 1 turns motion blur off
  --shutter DEG       how long the shutter is open: DEG/360 of a frame (default: 180)
  --json              print the path, size, frame count and timings as JSON

  mov-prores4444 (.mov), webm-vp9-alpha (.webm), png-seq and gif (.gif) have alpha: what the
  scene doesn't paint is transparent. png-seq writes a pattern (out-%05d.png) numbered by frame.
  raw (.bgra) is BGRA bytes.
  Either motion blur flag turns it on; a value you leave out is the scene's meta.motionBlur's,
  or the default.",
    ),
    (
        "probe",
        "  Prints a media file's duration, video size and fps, and audio format, and how it sounds:
  integrated loudness (LUFS), true peak (dBTP) and every silence of 2 s or more (below 60 dB
  under full scale). For a scene (.tsx or .jsx), the same for the audio render would mix, without
  drawing the video, and how far that mix goes over full scale.

  --json              print them as JSON",
    ),
    (
        "studio",
        "  Opens a preview window that reloads when you save.

  --at SECONDS        open paused at this time (default: 0; past the end: the last frame)

  Keys:
    Space             play or pause
    ← / →             back or forward one frame
    Home / End        first or last frame
    L                 loop on or off
    Cmd+Q / Ctrl+Q    quit (Cmd on macOS, Ctrl elsewhere); closing the window quits too
  Click or drag on the timeline's ruler to seek; click a sequence to go to its start.",
    ),
    (
        "update",
        "  Installs the newest release in place of this gve. A new version can change how a video looks.

  --json              print the versions before and after as JSON

  Other commands say when there's a newer release, at most once a day; GVE_NO_UPDATE=1 turns
  that off.",
    ),
    ("--version", "  Prints gve's version."),
];

/// GPUI font-rendering env vars that alter glyph rasterization pixels.
const FONT_RENDERING_ENV_VARS: &[&str] = &[
    "GPUI_FONTS_GAMMA",
    "GPUI_FONTS_GRAYSCALE_ENHANCED_CONTRAST",
    "GPUI_FONTS_SUBPIXEL_ENHANCED_CONTRAST",
];

fn main() -> Result<ExitCode> {
    let result = command();
    // A command can be done before the threads that open the GPU and compile its pipelines (when
    // the scene fails to load, say), and the driver's exit handlers would crash them.
    #[cfg(unix)]
    {
        if let Err(e) = &result {
            eprintln!("Error: {e:?}");
        }
        let _ = io::stdout().flush();
        let failed = !matches!(result, Ok(ExitCode::SUCCESS));
        // SAFETY: ends the process.
        unsafe { libc::_exit(failed.into()) }
    }
    #[cfg(not(unix))]
    result
}

fn command() -> Result<ExitCode> {
    // Clear font-rendering overrides before GPUI initializes so output pixels are deterministic.
    for var in FONT_RENDERING_ENV_VARS {
        // SAFETY: called on the main thread before spawning any threads.
        unsafe {
            std::env::remove_var(var);
        }
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((command, rest)) = args.split_first() else {
        bail!("{USAGE}");
    };
    // `help [command]`, or `--help`/`-h` anywhere: the usage on stdout, exit 0.
    let help = matches!(command.as_str(), "help" | "--help" | "-h");
    if help || rest.iter().any(|a| a == "--help" || a == "-h") {
        match if help { rest.first() } else { Some(command) } {
            None => println!("{USAGE}"),
            Some(topic) => println!(
                "{}",
                usage(topic).with_context(|| format!("unknown command '{topic}'\n\n{USAGE}"))?
            ),
        }
        return Ok(ExitCode::SUCCESS);
    }
    if let "frame" | "render" | "sheet" | "studio" = command.as_str() {
        WgpuHeadlessRenderer::open_gpu_early();
    }
    let result = run(command, rest);
    if let "check" | "frame" | "inspect" | "render" | "sheet" | "studio" = command.as_str() {
        update::notice();
    }
    result
}

/// Runs one command. `FAILURE` is for a command that did its work and found errors.
fn run(command: &str, rest: &[String]) -> Result<ExitCode> {
    let parse = |options, switches| Args::parse(rest, options, switches);
    match command {
        "--version" | "-V" => println!("gve {}", env!("CARGO_PKG_VERSION")),
        "new" => {
            let args = parse(&["--template"], &[])?;
            let dir = match args.positional.is_empty() {
                true => ".",
                false => args.positional("a folder")?,
            };
            let template = args.option("--template").unwrap_or("blank");
            update::update_and_rerun();
            let files = scaffold::new(Path::new(dir), template)?;
            match args.json {
                true => print_json(&json!({ "dir": dir, "template": template, "files": files })),
                false => println!(
                    "created {dir} from the {template} template ({} files). Next: gve check {}",
                    files.len(),
                    Path::new(dir).join("scene.tsx").display()
                ),
            }
        }
        "types" => {
            let args = parse(&["-o"], &[])?;
            ensure!(
                args.positional.is_empty(),
                "types takes no arguments\n\n{USAGE}"
            );
            let out = args.option("-o").unwrap_or("gve.d.ts");
            std::fs::write(out, js::declarations()).with_context(|| format!("writing {out}"))?;
            match args.json {
                true => print_json(&json!({ "out": out })),
                false => println!("wrote {out}"),
            }
        }
        "render" => {
            let args = parse(
                &[
                    "-o",
                    "--range",
                    "--quality",
                    "--preset",
                    "--encoder",
                    "--format",
                    "--shutter",
                ],
                &["--motion-blur"],
            )?;
            let scene = args.positional("a scene")?;
            let format = args
                .option("--format")
                .map(OutputFormat::parse)
                .transpose()?
                .unwrap_or(OutputFormat::Encoded(media::Format::Mp4));
            let quality = args
                .option("--quality")
                .map(Quality::parse)
                .transpose()?
                .unwrap_or(Quality::Standard);
            let preset = args
                .option("--preset")
                .map(render::x264_preset)
                .transpose()?;
            ensure!(
                preset.is_none() || format == OutputFormat::Encoded(media::Format::Mp4),
                "--preset is for mp4 (x264) only"
            );
            let encoder = args.option("--encoder").map(Encoder::parse).transpose()?;
            ensure!(
                encoder.is_none() || format == OutputFormat::Encoded(media::Format::Mp4),
                "--encoder is for mp4 only"
            );
            ensure!(
                encoder != Some(Encoder::Gpu) || preset.is_none() && quality != Quality::Lossless,
                "--encoder gpu can't take --preset or --quality lossless: those are x264's"
            );
            let out = args.option("-o").unwrap_or(format.default_output());
            let range = args
                .option("--range")
                .map(|s| parse_range(s, || Ok(Scene::load(scene)?.meta.fps)))
                .transpose()?;
            let config = RenderConfig {
                quality,
                preset,
                encoder,
                format,
                blur: args.blur_flags()?,
            };
            let start = Instant::now();
            let timings = render::render_video(scene, range, out, config)?;
            let total = start.elapsed();
            match args.json {
                true => {
                    let n = f64::from(timings.frames.max(1));
                    let ms = |d: std::time::Duration| d.as_secs_f64() * 1e3 / n;
                    let svg = timings.svg;
                    print_json(&json!({
                        "out": out,
                        "gpu": timings.gpu,
                        "gpu_encoder": timings.gpu_encoder,
                        "svg_route": timings.svg_route,
                        "width": timings.size.0,
                        "height": timings.size.1,
                        "frames": timings.frames,
                        "seconds": total.as_secs_f64(),
                        "peak_rss_mb": peak_rss_bytes().map(|b| b / (1 << 20)),
                        "ms_per_frame": {
                            "js": ms(timings.js),
                            "layout_paint": ms(timings.layout_paint),
                            "gpu_readback": ms(timings.gpu_readback),
                            "convert": ms(timings.color_convert),
                            "pipe_write": ms(timings.pipe_write),
                            // Parts of layout_paint.
                            "svg_parse": ms(svg.parse),
                            "svg_rasterize": ms(svg.rasterize),
                            "svg_convert": ms(svg.convert),
                            "svg_upload": ms(svg.upload),
                            "svg_build": ms(svg.build),
                            "svg_paint": ms(svg.paint),
                        },
                        "svg": {
                            "lookups": svg.lookups,
                            "parses": svg.parses,
                            "raster_lookups": svg.raster_lookups,
                            "rasters": svg.rasters,
                            "raster_megapixels": svg.pixels as f64 / 1e6,
                            "gpu_draws": svg.gpu_draws,
                        },
                    }))
                }
                false => timings.report(out, total),
            }
        }
        "frame" => {
            let args = parse(
                &["--t", "-o", "--scale", "--shutter"],
                &["--transparent", "--motion-blur"],
            )?;
            let scene_path = args.positional("a scene")?;
            let t = args.seconds("--t")?;
            let out = args.option("-o").unwrap_or("frame.png");
            let scale = args.option("--scale").map(str::parse::<f32>).transpose()?;
            ensure!(
                scale.is_none_or(|s| s > 0. && s <= 4.),
                "--scale must be in (0, 4]"
            );
            let scene = Scene::load(scene_path)?;
            scene.meta.ensure_inside("--t", t)?;
            let blur = MotionBlur::choose(scene.meta.motion_blur, args.blur_flags()?)?;
            let project = render::project_dir(scene_path);
            let mut renderer = Renderer::new(scene.meta, project, args.switch("--transparent"))?;
            if let Some(scale) = scale {
                renderer.set_scale(scale);
            }
            let image = renderer.render_exposure(render::exposure(&scene, t, blur)?)?;
            let size = image.size();
            save_png(image, Path::new(out))?;
            let (width, height) = (i32::from(size.width), i32::from(size.height));
            match args.json {
                true => print_json(&json!({
                    "out": out,
                    "t": t,
                    "width": width,
                    "height": height,
                })),
                false => println!("wrote {out} ({width}×{height})"),
            }
        }
        "sheet" => {
            let args = parse(&["--every", "--at", "--cols", "--width", "-o"], &[])?;
            let scene = args.positional("a scene")?;
            let times = match (args.option("--every"), args.option("--at")) {
                (Some(_), Some(_)) => bail!("give --every or --at, not both"),
                (Some(every), None) => {
                    let step = seconds(every)?;
                    ensure!(step > 0., "--every must be positive");
                    sheet::Times::Every(step)
                }
                (None, Some(at)) => sheet::Times::At(
                    at.split(',')
                        .map(|t| seconds(t.trim()))
                        .collect::<Result<_>>()?,
                ),
                (None, None) => sheet::Times::Spread,
            };
            let options = sheet::Options {
                times,
                cols: args.option("--cols").map(str::parse).transpose()?,
                width: args.option("--width").map(str::parse).transpose()?,
            };
            let out = args.option("-o").unwrap_or("sheet.png");
            let tiles = sheet::sheet(scene, &options, out)?;
            match args.json {
                true => print_json(&json!({ "out": out, "tiles": tiles })),
                false => {
                    println!("wrote {out}: {} frames", tiles.len());
                    for tile in &tiles {
                        if let Some(error) = &tile.error {
                            eprintln!("error at {:.2}s: {}", tile.t, error.message);
                        }
                    }
                }
            }
            if tiles.iter().any(|tile| tile.error.is_some()) {
                return Ok(ExitCode::FAILURE);
            }
        }
        "inspect" => {
            let args = parse(&["--t"], &[])?;
            let scene_path = args.positional("a scene")?;
            let t = args.seconds("--t")?;
            let scene = Scene::load_with_sources(scene_path)?;
            let meta = scene.meta;
            meta.ensure_inside("--t", t)?;
            let mut renderer = Renderer::new_layout_only(meta, render::project_dir(scene_path))?;
            let boxes = renderer.inspect(scene.frame(t)?)?;
            let canvas = gpui::size(meta.width as f32, meta.height as f32);
            let laid = inspect::tree(&boxes, canvas);
            match args.json {
                true => print_json(&json!({
                    "t": t,
                    "width": meta.width,
                    "height": meta.height,
                    "boxes": laid,
                })),
                false => {
                    let mut out = format!(
                        "t={t:.2}s on {}×{}: x,y w×h in video px, after transforms\n",
                        meta.width, meta.height
                    );
                    inspect::print(&laid, 0, &mut out);
                    print!("{out}");
                }
            }
        }
        "check" => {
            let args = parse(&[], &[])?;
            let scene = args.positional("a scene")?;
            let report = check::check(scene);
            match args.json {
                true => print_json(&report),
                false => print!("{}", report.human(scene)),
            }
            if report.errors > 0 {
                return Ok(ExitCode::FAILURE);
            }
        }
        "probe" => {
            let args = parse(&[], &[])?;
            let path = args.positional("a media file or scene")?;
            let file = Path::new(path);
            let scene = file
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("tsx") || e.eq_ignore_ascii_case("jsx"));
            // `over`: dB over full scale, for a scene's mix.
            let (info, sound, over) = if scene {
                let (meta, sound) = render::scene_loudness(file)?;
                let (sound, over) = sound.unzip();
                let info = media::MediaInfo {
                    duration: Some(meta.duration),
                    video: Some(media::VideoInfo {
                        width: meta.width,
                        height: meta.height,
                        fps: meta.fps,
                        rotation: 0,
                    }),
                    audio: sound.is_some().then_some(media::MIX_FORMAT),
                };
                (info, sound, over)
            } else {
                let info = media::probe(file)?;
                let sound = info.audio.as_ref().and_then(|_| {
                    media::loudness(file, info.duration)
                        .inspect_err(|e| eprintln!("warning: {e:#}"))
                        .ok()
                });
                (info, sound, None)
            };
            let mut value = json!({
                "duration": info.duration,
                "video": info.video.as_ref().map(|v| json!({
                    "width": v.width, "height": v.height, "fps": v.fps, "rotation": v.rotation,
                })),
                "audio": info.audio.as_ref().map(|a| json!({
                    "sample_rate": a.sample_rate, "channels": a.channels,
                    "loudness_lufs": sound.as_ref().and_then(|s| s.integrated),
                    "true_peak_dbtp": sound.as_ref().and_then(|s| s.true_peak),
                    "silent": sound.as_ref().map(|s| s.silent.iter()
                        .map(|(start, end)| json!({ "start": start, "end": end }))
                        .collect::<Vec<_>>()),
                })),
            });
            if let Some(over) = over {
                value["audio"]["over_full_scale_db"] = over.into();
            }
            match args.json {
                true => print_json(&value),
                false => {
                    let mut parts = vec![match info.duration {
                        Some(d) => format!("{d:.3}s"),
                        None => "no duration".into(),
                    }];
                    if let Some(v) = &info.video {
                        parts.push(format!(
                            "video {}×{} at {:.3} fps",
                            v.width, v.height, v.fps
                        ));
                    }
                    if let Some(a) = &info.audio {
                        parts.push(format!("audio {} Hz, {} ch", a.sample_rate, a.channels));
                    } else if scene {
                        parts.push("no audio".into());
                    }
                    println!("{path}: {}", parts.join(", "));
                    if let Some(sound) = &sound {
                        print!("{}", sound.human());
                    }
                    if let Some(over) = over {
                        match over > 0. {
                            true => println!(
                                "  the mix goes {over:.1} dB over full scale, so it's soft-clipped: lower the volumes"
                            ),
                            false => println!("  the mix stays within full scale"),
                        }
                    }
                }
            }
        }
        "studio" => {
            let args = parse(&["--at"], &[])?;
            let at = args.option("--at").map(seconds).transpose()?;
            studio::run(Path::new(args.positional("a scene")?), at.unwrap_or(0.))?;
        }
        "update" => {
            let args = parse(&[], &[])?;
            ensure!(
                args.positional.is_empty(),
                "update takes no arguments\n\n{USAGE}"
            );
            let (from, to) = (update::CURRENT, update::update()?);
            match args.json {
                true => print_json(&json!({ "from": from, "to": to })),
                false if from == to => println!("gve {from} is the newest version"),
                false => println!(
                    "updated gve {from} to {to}. What's new: {}/tag/v{to}",
                    update::RELEASES
                ),
            }
        }
        // Hidden: Studio's render thread timed without a window, for scripts/bench-check.
        "studio-bench" => {
            let args = parse(&[], &[])?;
            print_json(&studio::bench::run(Path::new(args.positional("a scene")?))?);
        }
        _ => bail!("unknown command '{command}'\n\n{USAGE}"),
    }
    Ok(ExitCode::SUCCESS)
}

/// One command's lines of `USAGE`, then its `HELP`; `None` for an unknown command.
fn usage(command: &str) -> Option<String> {
    let (_, help) = HELP.iter().find(|(name, _)| *name == command)?;
    let mut lines = USAGE.lines().skip_while(|l| {
        l.strip_prefix("  gve ").and_then(|l| l.split(' ').next()) != Some(command)
    });
    let mut block = vec![lines.next()?];
    // Continuation lines are indented past `  gve`.
    block.extend(lines.take_while(|l| l.starts_with("   ")));
    Some(format!("usage:\n{}\n\n{help}", block.join("\n")))
}

/// A command's arguments: positionals, `--name value` options, switches and `--json`.
struct Args {
    positional: Vec<String>,
    options: Vec<(&'static str, String)>,
    switches: Vec<&'static str>,
    json: bool,
}

impl Args {
    fn parse(args: &[String], options: &[&'static str], switches: &[&'static str]) -> Result<Self> {
        let mut parsed = Args {
            positional: Vec::new(),
            options: Vec::new(),
            switches: Vec::new(),
            json: false,
        };
        let mut args = args.iter().peekable();
        while let Some(arg) = args.next() {
            if let Some(&name) = options.iter().find(|o| **o == arg) {
                let value = args
                    .next()
                    .with_context(|| format!("{name} needs a value"))?;
                parsed.options.push((name, value.clone()));
            } else if let Some(&name) = switches.iter().find(|s| **s == arg) {
                parsed.switches.push(name);
                // `--motion-blur` may take a sample count (any number, so `8.5` gets a clear error).
                if name == "--motion-blur"
                    && let Some(n) = args.next_if(|n| n.parse::<f64>().is_ok())
                {
                    parsed.options.push((name, n.clone()));
                }
            } else if arg == "--json" {
                parsed.json = true;
            } else if arg.starts_with('-') && arg.parse::<f64>().is_err() {
                bail!("unknown option {arg}\n\n{USAGE}");
            } else {
                parsed.positional.push(arg.clone());
            }
        }
        Ok(parsed)
    }

    fn option(&self, name: &str) -> Option<&str> {
        self.options
            .iter()
            .rev()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    }

    fn switch(&self, name: &str) -> bool {
        self.switches.contains(&name)
    }

    /// `--motion-blur [S]` and `--shutter DEG`, if either was given.
    fn blur_flags(&self) -> Result<Option<BlurFlags>> {
        let shutter = self.option("--shutter");
        if !self.switch("--motion-blur") && shutter.is_none() {
            return Ok(None);
        }
        Ok(Some(BlurFlags {
            samples: self
                .option("--motion-blur")
                .map(|s| {
                    s.parse()
                        .ok()
                        .context("--motion-blur takes a whole number of samples (1–64)")
                })
                .transpose()?,
            shutter: shutter
                .map(|s| {
                    s.parse()
                        .with_context(|| format!("--shutter: '{s}' isn't a number of degrees"))
                })
                .transpose()?,
        }))
    }

    /// The one positional argument.
    fn positional(&self, what: &str) -> Result<&str> {
        match self.positional.as_slice() {
            [one] => Ok(one),
            [] => bail!("missing {what}\n\n{USAGE}"),
            [_, extra, ..] => bail!("unexpected argument {extra}\n\n{USAGE}"),
        }
    }

    /// A required time option, in seconds.
    fn seconds(&self, name: &str) -> Result<f64> {
        seconds(
            self.option(name)
                .with_context(|| format!("{name} SECONDS is required"))?,
        )
    }
}

/// Seconds, with or without an `s`: `2.5`, `2.5s`.
fn seconds(s: &str) -> Result<f64> {
    let t: f64 = s
        .strip_suffix('s')
        .unwrap_or(s)
        .parse()
        .with_context(|| format!("'{s}' isn't a number of seconds"))?;
    ensure!(
        t.is_finite() && t >= 0.,
        "'{s}' isn't a time: it must be ≥ 0"
    );
    Ok(t)
}

/// `A..B` in frames, or with a unit in seconds (`2s..4s`: the frames from 2 s up to 4 s).
fn parse_range(s: &str, fps: impl FnOnce() -> Result<f64>) -> Result<(u32, u32)> {
    let (a, b) = s
        .split_once("..")
        .context("--range must be A..B (frames) or As..Bs (seconds)")?;
    let fps = match s.contains('s') {
        true => fps()?,
        false => 0.,
    };
    let frame = |side: &str| -> Result<u32> {
        match side.strip_suffix('s') {
            Some(_) => Ok((seconds(side)? * fps - 1e-6).ceil().max(0.) as u32),
            None => side
                .parse()
                .with_context(|| format!("--range: '{side}' isn't a frame number")),
        }
    };
    Ok((frame(a)?, frame(b)?))
}

/// This process's peak resident memory (ffmpeg's isn't included), where the OS reports it.
fn peak_rss_bytes() -> Option<u64> {
    #[cfg(unix)]
    {
        // SAFETY: `getrusage` only writes the `rusage` it's given, which is plain data.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
            return None;
        }
        let max = u64::try_from(usage.ru_maxrss).ok()?;
        // macOS reports bytes, Linux kilobytes.
        Some(if cfg!(target_os = "macos") {
            max
        } else {
            max * 1024
        })
    }
    #[cfg(not(unix))]
    None
}

fn print_json(value: &impl serde::Serialize) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).expect("JSON values serialize")
    );
}

/// Saves a straight-alpha BGRA frame as a PNG.
fn save_png(image: BgraImage, path: &Path) -> Result<()> {
    to_rgba(image)?
        .save(path)
        .with_context(|| format!("writing {}", path.display()))
}

fn to_rgba(image: BgraImage) -> Result<image::RgbaImage> {
    let size = image.size();
    image::RgbaImage::from_raw_bgra(size.width.into(), size.height.into(), image.into_bytes())
        .context("converting frame to RGBA")
}

#[cfg(test)]
mod tests {
    use super::{Args, parse_range};

    #[test]
    fn motion_blur_takes_an_optional_sample_count() {
        for (args, samples, scene) in [
            (&["--motion-blur", "12", "s.tsx"][..], Some(12), "s.tsx"),
            (&["--motion-blur", "s.tsx"], None, "s.tsx"),
            (&["s.tsx", "--shutter", "90"], None, "s.tsx"),
        ] {
            let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            let args = Args::parse(&args, &["--shutter"], &["--motion-blur"]).unwrap();
            let flags = args.blur_flags().unwrap().unwrap();
            assert_eq!(
                (flags.samples, args.positional("").unwrap()),
                (samples, scene)
            );
        }
        for count in ["8.5", "-3"] {
            let args = ["--motion-blur", count, "s.tsx"].map(String::from);
            let args = Args::parse(&args, &[], &["--motion-blur"]).unwrap();
            let error = args.blur_flags().unwrap_err().to_string();
            assert!(
                error.contains("whole number of samples"),
                "{count}: {error}"
            );
        }
    }

    #[test]
    fn range_takes_frames_or_seconds() {
        let fps = || Ok(30.);
        assert_eq!(parse_range("10..20", fps).unwrap(), (10, 20));
        assert_eq!(parse_range("2s..4s", fps).unwrap(), (60, 120));
        assert_eq!(parse_range("0.5s..45", fps).unwrap(), (15, 45));
        assert!(parse_range("2..x", fps).is_err());
    }
}
