//! `gve sheet`: many frames in one image, each labelled with its time and active sequences, so
//! one look shows the whole video. The tiles render small; the sheet itself is a GVE frame of
//! `img`s and labels.

use std::{path::Path, sync::Arc};

use anyhow::{Context as _, Result};
use gpui::{ImageFrame, RenderImage};
use image::imageops::{self, FilterType};

use crate::{
    js::Scene,
    render::{self, Renderer},
    tree::{Element, Kind, Node},
};

pub enum Times {
    /// About 12 tiles over the whole video, plus each top-level sequence's start.
    Spread,
    Every(f64),
    At(Vec<f64>),
}

pub struct Options {
    pub times: Times,
    pub cols: Option<u32>,
    /// Tile width; by default the tile's longer side is 480 px.
    pub width: Option<u32>,
}

const GAP: u32 = 16;
const PAD: u32 = 20;
/// The label under each tile: its line height and the gap above it.
const LABEL: u32 = 20 + 6;

/// A tile: its time, the sequences active then, and the error if it failed.
#[derive(serde::Serialize)]
pub struct Shown {
    pub t: f64,
    pub sequences: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Failure>,
}

/// Why a tile failed, as `check` reports errors: the message, and `file:line:col` when known.
#[derive(serde::Serialize)]
pub struct Failure {
    pub message: String,
    pub at: Option<String>,
}

/// Renders the sheet to `out`; returns what each tile shows.
pub fn sheet(scene_path: &str, options: &Options, out: &str) -> Result<Vec<Shown>> {
    let scene = Scene::load(scene_path)?;
    let meta = scene.meta;
    let (times, mut first_frame) = times(&scene, &options.times)?;
    let long_side = meta.width.max(meta.height) as f32;
    let tile_w = options
        .width
        .unwrap_or((480. * meta.width as f32 / long_side).round() as u32)
        .clamp(16, meta.width);
    let scale = tile_w as f32 / meta.width as f32;
    let tile_h = (meta.height as f32 * scale).round() as u32;
    // Below half scale, glyphs snapped to device pixels visibly break letter spacing: render at
    // half and filter down.
    let render_scale = scale.max(0.5).min(1.);

    let mut renderer = Renderer::new(meta, render::project_dir(scene_path), false)?;
    renderer.set_scale(render_scale);
    let mut tiles = Vec::with_capacity(times.len());
    let mut shown = Vec::with_capacity(times.len());
    for (i, &t) in times.iter().enumerate() {
        let frame_result = if t == 0. {
            first_frame.take().map_or_else(|| scene.frame(t), Ok)
        } else {
            scene.frame(t)
        };
        let (names, picture) = match frame_result {
            Ok(tree) => {
                let names = active_sequences(&tree, t);
                let picture = match renderer.render_frame(tree) {
                    Ok(image) => {
                        let key = format!("__gve_sheet_tile_{i:03}");
                        let size = image.size();
                        let (w, h) = (u32::from(size.width), u32::from(size.height));
                        let bgra = if w != tile_w || h != tile_h {
                            // `Triangle` filters each of the 4 channels identically and
                            // independently, so resizing BGRA in place skips two channel swaps
                            // and a PNG round-trip while staying bit-identical.
                            let buf = image::ImageBuffer::<image::Rgba<u8>, Vec<u8>>::from_raw(
                                w,
                                h,
                                image.into_bytes(),
                            )
                            .context("reading tile pixels")?;
                            imageops::resize(&buf, tile_w, tile_h, FilterType::Triangle).into_raw()
                        } else {
                            image.into_bytes()
                        };
                        let frame = ImageFrame::from_bgra(tile_w, tile_h, bgra, Default::default())
                            .map_err(|e| anyhow::anyhow!("{e}"))?;
                        renderer
                            .insert_raster(key.clone(), Arc::new(RenderImage::from_frames([frame])));
                        Ok(key)
                    }
                    Err(e) => Err(format!("{e:#}")),
                };
                (names, picture)
            }
            Err(e) => (Vec::new(), Err(format!("{e:#}"))),
        };
        let frame = picture.as_deref().map_err(String::as_str);
        tiles.push(tile(tile_w, tile_h, t, frame, &names));
        shown.push(Shown {
            t,
            sequences: names,
            error: picture.err().map(|message| Failure {
                at: crate::check::location(&message),
                message,
            }),
        });
    }
    let cols = options
        .cols
        .unwrap_or_else(|| default_cols(tiles.len(), tile_w, tile_h))
        .clamp(1, tiles.len().max(1) as u32);
    let rows = (tiles.len() as u32).div_ceil(cols);
    let sheet_w = cols * tile_w + (cols - 1) * GAP + 2 * PAD;
    let sheet_h = rows * (tile_h + LABEL) + rows.saturating_sub(1) * GAP + 2 * PAD;
    let tree = Node::Element(Element::new(
        Kind::Div {},
        format!(
            "size-full flex flex-wrap content-start gap-[{GAP}px] p-[{PAD}px] bg-[#0b0b0e] text-white"
        ),
        tiles,
    ));
    renderer.resize(sheet_w, sheet_h, 1.0)?;
    let image = renderer.render_frame(tree)?;
    crate::save_png(image, Path::new(out))?;
    Ok(shown)
}

/// Columns that make the sheet about 16:9.
fn default_cols(tiles: usize, tile_w: u32, tile_h: u32) -> u32 {
    let ratio = (tile_h + LABEL) as f64 / tile_w as f64;
    ((tiles as f64 * ratio * 16. / 9.).sqrt().round() as u32).max(1)
}

/// One tile: the frame (or the error that stopped it) over its time and sequence names.
fn tile(w: u32, h: u32, t: f64, frame: Result<&str, &str>, names: &[String]) -> Node {
    let div = |class: String, children: Vec<Node>| Node::Element(Element::new(Kind::Div {}, class, children));
    let picture = match frame {
        Ok(file) => Node::Element(Element::new(
            Kind::Img { src: file.into() },
            format!("w-[{w}px] h-[{h}px]"),
            Vec::new(),
        )),
        Err(message) => div(
            format!(
                "w-[{w}px] h-[{h}px] p-3 bg-red-950 text-red-200 text-[13px] leading-[18px] overflow-hidden"
            ),
            vec![Node::Text(message.lines().next().unwrap_or_default().into())],
        ),
    };
    div(
        format!("flex flex-col gap-[6px] w-[{w}px]"),
        vec![
            picture,
            div(
                "flex gap-2 text-[14px] leading-[20px] whitespace-nowrap".into(),
                vec![
                    div(
                        "font-semibold tabular-nums".into(),
                        vec![Node::Text(format!("{t:.2}s"))],
                    ),
                    div(
                        "flex-1 min-w-0 truncate text-neutral-400".into(),
                        vec![Node::Text(names.join(" · "))],
                    ),
                ],
            ),
        ],
    )
}

/// The names of the sequences active at `t`, outermost first, without the default names.
fn active_sequences(tree: &Node, t: f64) -> Vec<String> {
    let mut names = Vec::new();
    let mut stack = vec![tree];
    while let Some(node) = stack.pop() {
        let Node::Element(e) = node else {
            continue;
        };
        if let Kind::Sequence {
            name,
            from,
            duration,
        } = &e.kind
            && !e.children.is_empty()
            && (*from..from + duration).contains(&t)
            && !matches!(name.as_str(), "Sequence" | "Loop")
            && !names.contains(name)
        {
            names.push(name.clone());
        }
        stack.extend(e.children.iter().rev());
    }
    names
}

/// The windows of the sequences that aren't inside another one (always in the tree).
fn top_level_sequences(node: &Node) -> Vec<(f64, f64)> {
    match node {
        Node::Element(e) => match e.kind {
            Kind::Sequence { from, duration, .. } => vec![(from, duration)],
            _ => e.children.iter().flat_map(top_level_sequences).collect(),
        },
        Node::Text(_) => Vec::new(),
    }
}

/// The frame times to show, each on a frame, plus frame 0's tree when `Spread` already evaluated it.
fn times(scene: &Scene, times: &Times) -> Result<(Vec<f64>, Option<Node>)> {
    let meta = scene.meta;
    let last = f64::from(meta.total_frames().saturating_sub(1)) / meta.fps;
    let mut first_frame = None;
    let mut out: Vec<f64> = match times {
        Times::At(at) => {
            if let Some(t) = at.iter().find(|&&t| t >= meta.duration) {
                anyhow::bail!(
                    "--at {t}s is past the end: the video is {}s long (meta.duration)",
                    meta.duration
                );
            }
            at.clone()
        }
        Times::Every(step) => (0..)
            .map(|k| f64::from(k) * step)
            .take_while(|t| *t <= last + 1e-9)
            .collect(),
        Times::Spread => {
            const TILES: u32 = 12;
            let mut spread: Vec<f64> = (0..TILES)
                .map(|k| last * f64::from(k) / f64::from(TILES - 1))
                .collect();
            // Each top-level sequence's first frame, unless a tile is already close.
            let close = meta.duration / 40.;
            let tree = scene.frame(0.)?;
            for (from, duration) in top_level_sequences(&tree) {
                if duration > 0.
                    && from < meta.duration
                    && !spread.iter().any(|t| (t - from).abs() < close)
                {
                    spread.push(from);
                }
            }
            first_frame = Some(tree);
            spread
        }
    };
    // Snap to frames (the first at or after each time), in order, once each.
    for t in &mut out {
        *t = ((*t * meta.fps - 1e-6).ceil().max(0.) / meta.fps).min(last);
    }
    out.sort_by(f64::total_cmp);
    out.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    anyhow::ensure!(!out.is_empty(), "no frames to show");
    Ok((out, first_frame))
}
