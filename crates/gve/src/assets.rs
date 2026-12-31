//! Fonts, images, SVGs and video frames. Everything loads synchronously and is cached, so a
//! frame is complete on its first draw and there's nothing to settle before capture.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet, hash_map},
    fmt, fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    ops::RangeInclusive,
    path::{Component, Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use gpui::{
    Bounds, DefiniteLength, DevicePixels, Global, Hsla, ImageFrame, ParsedSvg, Pixels, RenderImage,
    Rgba, SharedString, Size, SvgCell, SvgRenderer, SvgSize, px, relative, size,
};

use crate::{
    media::{self, MediaInfo, VideoDecoder},
    style::{ObjectFit, Offset, css_color},
    svg_gpu,
};

pub const SANS: &str = "IBM Plex Sans";
pub const SERIF: &str = "IBM Plex Serif";
pub const MONO: &str = "Lilex";
/// `font-sans`, as elements inherit it: which family draws it depends on the weight
/// (`Assets::drawn_family`).
pub const SANS_SERIF: &str = "sans-serif";
/// Draws `font-sans` at the weights Plex Sans lacks, 800 and up.
pub const INTER: &str = "Inter";
/// Inter's variable upright (weights 100 to 900), from Google Fonts, under the SIL Open Font
/// License. Its character map leaves out the emoji Plex Sans lacks (⏏Ⓜ▪▶◀☀♥⚠❤⬆⬜), so a project's
/// emoji font draws them in heavy text too.
const INTER_FONT: &[u8] = include_bytes!("../../../assets/fonts/inter/Inter-Variable.ttf");

/// IBM Plex Sans and Lilex ship with GPUI; IBM Plex Serif and Plex Sans Light, Medium and Bold are
/// in `assets/fonts` (Light and Medium without italics; italic text there uses another weight).
/// All are under the SIL Open Font License.
const BUNDLED: &[&[u8]] = &[
    include_bytes!("../../../vendor/gpui/assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf"),
    include_bytes!("../../../vendor/gpui/assets/fonts/ibm-plex-sans/IBMPlexSans-Italic.ttf"),
    include_bytes!("../../../vendor/gpui/assets/fonts/ibm-plex-sans/IBMPlexSans-SemiBold.ttf"),
    include_bytes!(
        "../../../vendor/gpui/assets/fonts/ibm-plex-sans/IBMPlexSans-SemiBoldItalic.ttf"
    ),
    include_bytes!("../../../assets/fonts/ibm-plex-sans/IBMPlexSans-Light.ttf"),
    include_bytes!("../../../assets/fonts/ibm-plex-sans/IBMPlexSans-Medium.ttf"),
    include_bytes!("../../../assets/fonts/ibm-plex-sans/IBMPlexSans-Bold.ttf"),
    include_bytes!("../../../assets/fonts/ibm-plex-sans/IBMPlexSans-BoldItalic.ttf"),
    include_bytes!("../../../assets/fonts/ibm-plex-serif/IBMPlexSerif-Regular.ttf"),
    include_bytes!("../../../assets/fonts/ibm-plex-serif/IBMPlexSerif-Italic.ttf"),
    include_bytes!("../../../assets/fonts/ibm-plex-serif/IBMPlexSerif-Bold.ttf"),
    include_bytes!("../../../assets/fonts/ibm-plex-serif/IBMPlexSerif-BoldItalic.ttf"),
    include_bytes!("../../../vendor/gpui/assets/fonts/lilex/Lilex-Regular.ttf"),
    include_bytes!("../../../vendor/gpui/assets/fonts/lilex/Lilex-Italic.ttf"),
    include_bytes!("../../../vendor/gpui/assets/fonts/lilex/Lilex-Bold.ttf"),
    include_bytes!("../../../vendor/gpui/assets/fonts/lilex/Lilex-BoldItalic.ttf"),
];

/// The bundled fonts, then every font file (`FONT_EXTENSIONS`) in the project's `fonts/` folder
/// (by name), along with the paths of those project font files. A `.ttc`/`.otc` collection is
/// one entry with several faces.
pub fn fonts_with_paths(project: &Path) -> Result<(Vec<Cow<'static, [u8]>>, Vec<PathBuf>)> {
    let mut fonts: Vec<_> = BUNDLED.iter().map(|f| Cow::Borrowed(*f)).collect();
    let mut loaded_paths = Vec::new();
    let dir = project.join("fonts");
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((fonts, loaded_paths)),
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    let mut paths = entries
        .map(|entry| Ok(entry?.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.retain(|p| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| FONT_EXTENSIONS.iter().any(|f| e.eq_ignore_ascii_case(f)))
    });
    paths.sort();
    for path in paths {
        let file = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        match sfnt(file) {
            Ok((font, broken)) => {
                if let Some(e) = broken {
                    eprintln!("warning: {}: skipped a broken face ({e})", path.display());
                }
                loaded_paths.push(path);
                fonts.push(Cow::Owned(font));
            }
            Err(e) => eprintln!(
                "warning: {}: not a usable font ({e}); skipped",
                path.display()
            ),
        }
    }
    Ok((fonts, loaded_paths))
}

const FONT_EXTENSIONS: [&str; 6] = ["ttf", "otf", "ttc", "otc", "woff", "woff2"];

/// A font file as TrueType/OpenType bytes, which is all the text system reads: WOFF and WOFF2
/// (web fonts) are decompressed. With what's wrong with a face left out of a collection, if any.
fn sfnt(file: Vec<u8>) -> Result<(Vec<u8>, Option<String>), String> {
    let mut font = match file.get(..4) {
        Some(b"wOF2") => wuff::decompress_woff2(&file).map_err(|_| "invalid WOFF2 data")?,
        Some(b"wOFF") => wuff::decompress_woff1(&file).map_err(|_| "invalid WOFF data")?,
        _ => file,
    };
    let mut broken = None;
    if font.starts_with(b"ttcf") {
        broken = keep_usable_faces(&mut font)?;
    } else {
        ttf_parser::Face::parse(&font, 0).map_err(|e| e.to_string())?;
    }
    Ok((font, broken))
}

/// Takes the broken faces off a collection's list of faces, and Apple's private ones (their
/// family starts with a dot, like `.Apple Color Emoji UI`) unless it has no others. Edited in
/// place: the faces share tables, and every reader of the collection then sees the same faces.
/// Returns what's wrong with a broken one.
fn keep_usable_faces(font: &mut [u8]) -> Result<Option<String>, String> {
    // The header: `ttcf`, version, face count, then each face's offset, all 4 bytes.
    let count = ttf_parser::fonts_in_collection(font).ok_or("invalid collection")? as usize;
    let (offsets, _) = font[12..].as_chunks::<4>();
    let offsets = (offsets.get(..count)).ok_or("its list of faces is cut off")?;
    let (mut public, mut private, mut error) = (Vec::new(), Vec::new(), None);
    for (index, offset) in (0..).zip(offsets) {
        match ttf_parser::Face::parse(font, index) {
            Ok(face) if is_private(&face) => private.push(*offset),
            Ok(_) => public.push(*offset),
            Err(e) => error = Some(e.to_string()),
        }
    }
    let kept = if public.is_empty() { private } else { public };
    if kept.is_empty() {
        return Err(error.unwrap_or("it has no faces".into()));
    }
    if kept.len() < count {
        // Version 1: version 2 has a signature after the list, which is now shorter.
        font[4..8].copy_from_slice(&[0, 1, 0, 0]);
        font[8..12].copy_from_slice(&(kept.len() as u32).to_be_bytes());
        font[12..12 + 4 * kept.len()].copy_from_slice(kept.as_flattened());
    }
    Ok(error)
}

fn is_private(face: &ttf_parser::Face) -> bool {
    face.names().into_iter().any(|n| {
        let dot: &[u8] = if n.is_unicode() { b"\0." } else { b"." };
        n.name_id == ttf_parser::name_id::FAMILY && n.name.starts_with(dot)
    })
}

/// The bundled fonts, then every font file in the project's `fonts/` folder (by name).
/// A file that isn't a font is skipped with a warning (GPUI would ignore it silently).
pub fn fonts(project: &Path) -> Result<Vec<Cow<'static, [u8]>>> {
    Ok(fonts_with_paths(project)?.0)
}

/// Adds the bundled Inter, which is upright, unless the project has its own; true if added.
pub fn add_inter(fonts: &mut Vec<Cow<'static, [u8]>>) -> bool {
    let own = faces(fonts).iter().any(|f| f.family == INTER && !f.italic);
    if !own {
        fonts.push(Cow::Borrowed(INTER_FONT));
    }
    !own
}

/// A decoded image or a parsed SVG, ready to paint.
#[derive(Clone)]
pub enum Media {
    Raster(Arc<RenderImage>),
    Vector(Vector),
    Video(Clip),
}

/// A `<video>` node's frame: which clip, and the time in it to show.
#[derive(Clone)]
pub struct Clip {
    path: PathBuf,
    key: String,
    time: f64,
    /// The video's display size in CSS px.
    pub size: Size<f32>,
    /// What it's decoded at: its display size, scaled down to fit the canvas. One size per clip
    /// keeps one decoder per clip however the element animates; the GPU scales the frame.
    decoded: (u32, u32),
}

/// A font face, for telling when text asks for a weight or style a family lacks.
pub struct Face {
    family: String,
    /// The weights it draws: its own, or the range of a variable font's weight axis.
    weights: RangeInclusive<u16>,
    italic: bool,
}

/// The faces in `fonts`, by typographic family (so "IBM Plex Sans Light" is IBM Plex Sans 300).
pub fn faces(fonts: &[Cow<'static, [u8]>]) -> Vec<Face> {
    fonts
        .iter()
        .flat_map(|font| {
            let count = ttf_parser::fonts_in_collection(font).unwrap_or(1);
            (0..count).map(move |index| (font, index))
        })
        .filter_map(|(font, index)| {
            let face = ttf_parser::Face::parse(font, index).ok()?;
            let name = |id| {
                let names = || face.names().into_iter().filter(move |n| n.name_id == id);
                let unicode = names().filter(|n| n.is_unicode()).find_map(|n| {
                    let units = n.name.chunks_exact(2);
                    let utf16 = units.map(|b| u16::from_be_bytes([b[0], b[1]]));
                    char::decode_utf16(utf16).collect::<Result<String, _>>().ok()
                });
                // Most of Helvetica Neue's faces are named in Mac Roman only. Its ASCII is ASCII.
                unicode.or_else(|| {
                    let roman = names().find(|n| {
                        n.platform_id == ttf_parser::PlatformId::Macintosh
                            && n.encoding_id == 0
                            && n.name.is_ascii()
                    })?;
                    String::from_utf8(roman.name.to_vec()).ok()
                })
            };
            let family = name(ttf_parser::name_id::TYPOGRAPHIC_FAMILY)
                .or_else(|| name(ttf_parser::name_id::FAMILY))?;
            let weight = face.weight().to_number();
            let weights = (face.variation_axes().into_iter())
                .find(|axis| axis.tag == ttf_parser::Tag::from_bytes(b"wght"))
                .map_or(weight..=weight, |axis| {
                    axis.min_value.round() as u16..=axis.max_value.round() as u16
                });
            Some(Face {
                family,
                weights,
                italic: face.is_italic(),
            })
        })
        .collect()
}

/// What an SVG is drawn as on a hardware GPU, bottom to top.
pub enum Part {
    Shape(svg_gpu::Shape),
    Raster(Vector),
}

#[derive(Clone)]
pub struct Vector {
    key: u64,
    tree: Rc<ParsedSvg>,
    /// The SVG's own size in CSS px, which lays it out.
    pub size: Size<f32>,
    /// The size of what's drawn, which is fitted into its box.
    pub drawn: Size<f32>,
    /// What an inline root's `width` and `height` size it to.
    pub attributes: Size<Option<DefiniteLength>>,
    /// How an inline SVG fits its box, by its root's `preserveAspectRatio`.
    pub fit: (ObjectFit, [Offset; 2]),
    /// An inline SVG's colors that can't be parsed, as `<path> fill: value`.
    pub unknown_colors: Rc<[String]>,
}

impl Media {
    /// Natural size in CSS px.
    pub fn size(&self) -> Size<f32> {
        match self {
            Media::Raster(image) => image.size(0).map(|d| i32::from(d) as f32),
            Media::Vector(vector) => vector.size,
            Media::Video(clip) => clip.size,
        }
    }
}

/// Per-window asset caches. Entries unused for a whole frame are dropped, so animated SVG
/// markup or image sequences don't accumulate (GPUI frees atlas tiles of dropped images), and
/// video decoders (with their ffmpeg processes) stop when their clip leaves the frame.
pub struct Assets {
    root: PathBuf,
    /// Registered font families (bundled and project).
    families: Vec<String>,
    faces: Vec<Face>,
    /// The frame size: videos are decoded no larger.
    canvas: Size<f32>,
    frame: u64,
    files: HashMap<PathBuf, Cached<Result<Media, String>>>,
    /// In-memory rasters registered directly (used by `gve sheet` to avoid temp PNG files).
    memory_rasters: HashMap<String, Arc<RenderImage>>,
    svgs: HashMap<u64, Cached<Result<Vector, String>>>,
    rasters: HashMap<(u64, Size<DevicePixels>), Cached<Option<Arc<RenderImage>>>>,
    cells: HashMap<(u64, Size<DevicePixels>), Cached<Option<Rc<[SvgCell]>>>>,
    /// What cells are drawn in.
    cell_canvas: Vec<u8>,
    /// Whether SVGs draw as GPU paths where they can (#82; set by the renderer), and those paths
    /// by SVG and target bounds, `None` where they can't.
    pub svg_paths: bool,
    parts: HashMap<(u64, [u32; 4]), Cached<Option<Rc<[Part]>>>>,
    /// Media files' streams, by path.
    probes: HashMap<PathBuf, Cached<Result<MediaInfo, String>>>,
    /// One decoder per clip: path and media key.
    decoders: HashMap<(PathBuf, String), Cached<VideoDecoder>>,
    /// The media keys in this frame, which must be distinct.
    media_keys: HashSet<String>,
    /// Why this frame can't be rendered (a video that failed to decode, a missing audio file,
    /// a shared media key); it must not be captured.
    failure: Option<Failure>,
    /// Project files (fonts, images, SVGs, media) this renderer has read, for Studio's fast watch.
    watched: HashSet<PathBuf>,
    /// Parsed Tailwind class strings, reused across frames.
    classes: HashMap<String, Rc<crate::style::Parsed>>,
    /// Diagnostics already reported; each is reported once per run.
    reported: HashSet<String>,
    /// Where warnings go instead of stderr while `gve check` collects them.
    pub collected: Option<Vec<Warning>>,
    pub svg_stats: SvgStats,
}

/// What SVGs cost since the renderer started, for `gve render --json`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SvgStats {
    /// SVGs looked up (inline markup and SVG files), and parsed on a cache miss (twice: usvg for
    /// the size, GPUI's tree).
    pub lookups: u32,
    pub parses: u32,
    pub parse: Duration,
    /// Rasters looked up, and drawn on a cache miss: resvg, then un-premultiplying to BGRA.
    pub raster_lookups: u32,
    pub rasters: u32,
    pub pixels: u64,
    pub rasterize: Duration,
    pub convert: Duration,
    /// SVGs drawn as GPU paths; building their paths from the usvg tree (transform,
    /// stroke, split into monotone curves); and painting them (binning curves into tiles).
    pub gpu_draws: u32,
    pub build: Duration,
    pub paint: Duration,
    /// Painting SVG rasters: on a new raster, GPUI allocates atlas tiles and copies the pixels
    /// into its upload queue (the GPU copy happens later, at submit).
    pub upload: Duration,
}

/// A problem with a frame's input that doesn't stop it: where, and what (with the fix).
#[derive(Clone, Debug)]
pub struct Warning {
    pub about: About,
    /// An element path (`div[0] > span[2]`, `#id`).
    pub at: String,
    /// The element's `Source`.
    pub source: Option<String>,
    pub message: String,
}

/// Why a frame can't be drawn.
#[derive(Debug)]
pub struct Failure {
    /// The `Source` of the element it's about.
    pub source: Option<String>,
    pub message: String,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum About {
    /// A class or style key.
    Style,
    /// An image, SVG, video or font.
    Asset,
}

impl Global for Assets {}

struct Cached<T> {
    value: T,
    used: u64,
}

/// Returns the cached value, creating it on a miss, and marks it used this frame.
fn cached<K: Hash + Eq, T: Clone>(
    map: &mut HashMap<K, Cached<T>>,
    frame: u64,
    key: K,
    make: impl FnOnce() -> T,
) -> T {
    let entry = map.entry(key).or_insert_with(|| Cached {
        value: make(),
        used: frame,
    });
    entry.used = frame;
    entry.value.clone()
}

impl Assets {
    pub fn new(
        root: PathBuf,
        families: Vec<String>,
        faces: Vec<Face>,
        canvas: Size<f32>,
        font_paths: Vec<PathBuf>,
    ) -> Self {
        Self {
            root,
            families,
            faces,
            canvas,
            frame: 0,
            files: HashMap::new(),
            memory_rasters: HashMap::new(),
            svgs: HashMap::new(),
            rasters: HashMap::new(),
            cells: HashMap::new(),
            cell_canvas: Vec::new(),
            svg_paths: false,
            parts: HashMap::new(),
            probes: HashMap::new(),
            decoders: HashMap::new(),
            media_keys: HashSet::new(),
            failure: None,
            watched: font_paths.into_iter().collect(),
            classes: HashMap::new(),
            reported: HashSet::new(),
            collected: None,
            svg_stats: SvgStats::default(),
        }
    }

    /// Project files (fonts, images, SVGs, media) read by this renderer.
    pub fn watched_files(&self) -> Vec<PathBuf> {
        self.watched.iter().cloned().collect()
    }

    /// Registers an in-memory raster image under `key` (resolved before disk lookup in `file`).
    pub fn insert_raster(&mut self, key: String, image: Arc<RenderImage>) {
        self.memory_rasters.insert(key, image);
    }

    /// Updates the canvas dimensions used to cap decoded video sizes.
    pub fn set_canvas(&mut self, canvas: Size<f32>) {
        self.canvas = canvas;
    }

    /// Parses a Tailwind `class` string, caching the result across frames.
    pub fn parse_class(&mut self, class: &str) -> Rc<crate::style::Parsed> {
        if let Some(parsed) = self.classes.get(class) {
            return parsed.clone();
        }
        if self.classes.len() >= 2048 {
            self.classes.clear();
        }
        let parsed = Rc::new(crate::style::parse_class(class));
        self.classes.insert(class.to_owned(), parsed.clone());
        parsed
    }

    /// Reports a warning about `at` unless `key` was reported before: to stderr, or to
    /// `collected` while it's set.
    pub fn report(
        &mut self,
        key: String,
        about: About,
        at: impl fmt::Display,
        source: Option<&str>,
        message: impl FnOnce() -> String,
    ) {
        if !self.reported.insert(key) {
            return;
        }
        let warning = Warning {
            about,
            at: at.to_string(),
            source: source.map(str::to_owned),
            message: message(),
        };
        match &mut self.collected {
            Some(warnings) => warnings.push(warning),
            None => eprintln!("warning: {}: {}", warning.at, warning.message),
        }
    }

    /// Drops what the previous frame didn't use.
    pub fn begin_frame(&mut self) {
        let last = self.frame;
        self.frame += 1;
        self.files.retain(|_, e| e.used >= last);
        self.svgs.retain(|_, e| e.used >= last);
        self.rasters.retain(|_, e| e.used >= last);
        self.cells.retain(|_, e| e.used >= last);
        self.parts.retain(|_, e| e.used >= last);
        self.probes.retain(|_, e| e.used >= last);
        self.decoders.retain(|_, e| e.used >= last);
        self.media_keys.clear();
    }

    /// Marks the frame as unrenderable, keeping the first reason.
    pub fn fail(&mut self, reason: Failure) {
        self.failure.get_or_insert(reason);
    }

    /// Why this frame can't be rendered, if it can't.
    pub fn take_failure(&mut self) -> Option<Failure> {
        self.failure.take()
    }

    /// Records a media key for this frame; false if another element already has it.
    pub fn claim_media_key(&mut self, key: &str) -> bool {
        self.media_keys.insert(key.to_owned())
    }

    /// The face text in `family` at `weight` (and `italic`) is drawn with, if the family lacks
    /// that exact face: the nearest by CSS font matching, as `(weight, italic)`.
    pub fn substitute_face(&self, family: &str, weight: u16, italic: bool) -> Option<(u16, bool)> {
        let faces: Vec<_> = self.faces.iter().filter(|f| f.family == family).collect();
        if faces.is_empty()
            || faces
                .iter()
                .any(|f| f.weights.contains(&weight) && f.italic == italic)
        {
            return None;
        }
        // The style first (an italic, else upright), then the weight.
        let styled: Vec<_> = match faces.iter().any(|f| f.italic == italic) {
            true => faces.into_iter().filter(|f| f.italic == italic).collect(),
            false => faces,
        };
        // Each face's weight nearest the one asked for.
        let weights = || styled.iter().map(|f| weight.clamp(*f.weights.start(), *f.weights.end()));
        let lighter = weights().filter(|&w| w <= weight).max();
        let heavier = weights().filter(|&w| w >= weight).min();
        let up_to_500 = weights().filter(|&w| w >= weight && w <= 500).min();
        let chosen = match weight {
            400..=500 => up_to_500.or(lighter).or(heavier),
            ..400 => lighter.or(heavier),
            _ => heavier.or(lighter),
        }?;
        Some((chosen, styled.iter().any(|f| f.italic)))
    }

    /// The registered family that draws text in `family` (from `Assets::family`): for `font-sans`,
    /// IBM Plex Sans, or Inter from 800 up if it has the face and Plex Sans doesn't.
    pub fn drawn_family(&self, family: &SharedString, weight: u16, italic: bool) -> SharedString {
        if family != SANS_SERIF {
            return family.clone();
        }
        let lacks = |family| self.substitute_face(family, weight, italic).is_some();
        match weight >= 800 && lacks(SANS) && !lacks(INTER) {
            true => INTER.into(),
            false => SANS.into(),
        }
    }

    /// The registered family for a CSS family name; the generic names map to the bundled fonts,
    /// `sans-serif` through `drawn_family`.
    pub fn family(&self, name: &str) -> Result<SharedString, String> {
        match name {
            SANS_SERIF => return Ok(SANS_SERIF.into()),
            "serif" => return Ok(SERIF.into()),
            "monospace" => return Ok(MONO.into()),
            _ => {}
        }
        // CSS matches family names case-insensitively.
        self.families
            .iter()
            .find(|f| f.eq_ignore_ascii_case(name))
            .map(|f| f.clone().into())
            .ok_or_else(|| {
                format!(
                    "font family '{name}' isn't bundled or in the project's fonts/ folder; \
                     using {SANS}"
                )
            })
    }

    /// A project image (PNG, JPG, WebP, GIF or SVG), decoded once. An SVG file, like an `<img>`
    /// in a browser, doesn't inherit the page's font or color.
    pub fn file(&mut self, src: &str, svg: &SvgRenderer) -> Result<Media, String> {
        if let Some(image) = self.memory_rasters.get(src) {
            return Ok(Media::Raster(image.clone()));
        }
        let path = self.path(src)?;
        self.watched.insert(path.clone());
        let frame = self.frame;
        let is_svg = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
        if is_svg {
            // Counted here: on a hit, the file cache answers without asking `vector`.
            self.svg_stats.lookups += 1;
        }
        let (svgs, stats) = (&mut self.svgs, &mut self.svg_stats);
        cached(&mut self.files, frame, path.clone(), || {
            let bytes = fs::read(&path).map_err(|e| format!("can't read {src}: {e}"))?;
            if is_svg {
                let markup = String::from_utf8(bytes).map_err(|_| format!("{src} isn't UTF-8"))?;
                return vector(svgs, stats, frame, &markup, &[], svg).map(Media::Vector);
            }
            decode(&bytes).map_err(|e| format!("can't decode {src}: {e}"))
        })
    }

    /// A project media file's streams, probed once.
    pub fn probe(&mut self, src: &str) -> Result<MediaInfo, String> {
        let path = self.path(src)?;
        self.watched.insert(path.clone());
        cached(&mut self.probes, self.frame, path.clone(), || {
            media::probe(&path).map_err(|e| format!("{e:#}"))
        })
    }

    /// A project video's frame at media time `time`, for the clip `key`. Decoded when painted,
    /// by `video_frame`.
    pub fn video(&mut self, src: &str, time: f64, key: &str) -> Result<Media, String> {
        let video = self
            .probe(src)?
            .video
            .ok_or(format!("{src} has no video stream"))?;
        let natural = size(video.width as f32, video.height as f32);
        let fit = (self.canvas.width / natural.width)
            .min(self.canvas.height / natural.height)
            .min(1.);
        let decoded = natural.map(|l| ((l * fit).round() as u32).max(1));
        Ok(Media::Video(Clip {
            path: self.path(src)?,
            key: key.to_owned(),
            time,
            size: natural,
            decoded: (decoded.width, decoded.height),
        }))
    }

    /// `clip`'s frame. The image it replaces is dropped, so GPUI frees its atlas tile and long
    /// videos don't grow the atlas. On failure, `take_failure` says why.
    pub fn video_frame(&mut self, clip: &Clip) -> Option<Arc<RenderImage>> {
        let failed = |e: anyhow::Error| Failure {
            source: None,
            message: format!("decoding video {}: {e:#}", clip.path.display()),
        };
        let key = (clip.path.clone(), clip.key.clone());
        let decoder = match self.decoders.entry(key) {
            hash_map::Entry::Occupied(entry) => Ok(entry.into_mut()),
            hash_map::Entry::Vacant(entry) => VideoDecoder::open(&clip.path, clip.decoded)
                .map(|value| entry.insert(Cached { value, used: 0 })),
        };
        let frame = decoder.and_then(|decoder| {
            decoder.used = self.frame;
            decoder.value.frame_at(clip.time)
        });
        frame
            .map_err(|e| self.failure.get_or_insert(failed(e)))
            .ok()
    }

    /// `src` inside the project folder.
    fn path(&self, src: &str) -> Result<PathBuf, String> {
        let relative = Path::new(src);
        if !relative
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err(format!(
                "src '{src}' must be a path inside the project folder"
            ));
        }
        Ok(self.root.join(relative))
    }

    /// Inline SVG markup, parsed once per distinct markup. Like HTML, its text inherits the
    /// surrounding font `family` and `currentColor` is the surrounding text `color`.
    pub fn svg(
        &mut self,
        markup: &str,
        family: &str,
        color: Hsla,
        svg: &SvgRenderer,
    ) -> Result<Vector, String> {
        let color = rgba(color);
        let inherited = [("font-family", family), ("color", color.as_str())];
        self.svg_stats.lookups += 1;
        vector(
            &mut self.svgs,
            &mut self.svg_stats,
            self.frame,
            markup,
            &inherited,
            svg,
        )
    }

    /// `vector` rasterized at exactly `size` device pixels, once per size.
    pub fn raster(
        &mut self,
        vector: &Vector,
        size: Size<DevicePixels>,
        svg: &SvgRenderer,
    ) -> Option<Arc<RenderImage>> {
        let stats = &mut self.svg_stats;
        stats.raster_lookups += 1;
        cached(&mut self.rasters, self.frame, (vector.key, size), || {
            let (image, timings) = svg
                .render_parsed_timed(&vector.tree, SvgSize::ExactSize(size))
                .ok()?;
            stats.rasters += 1;
            stats.pixels += (size.width.0 as u64) * (size.height.0 as u64);
            stats.rasterize += timings.rasterize;
            stats.convert += timings.convert;
            Some(image)
        })
    }

    /// Whether this frame or the last drew `vector` with `raster`.
    pub fn has_raster(&self, vector: &Vector, size: Size<DevicePixels>) -> bool {
        self.rasters.contains_key(&(vector.key, size))
    }

    /// Like `raster`, in cells and without the empty ones. They only look the same where each
    /// pixel of the raster is one of the frame's.
    pub fn cells(
        &mut self,
        vector: &Vector,
        size: Size<DevicePixels>,
        svg: &SvgRenderer,
    ) -> Option<Rc<[SvgCell]>> {
        let stats = &mut self.svg_stats;
        stats.raster_lookups += 1;
        cached(&mut self.cells, self.frame, (vector.key, size), || {
            let (cells, timings) = svg
                .render_parsed_cells(&vector.tree, size, &mut self.cell_canvas)
                .ok()?;
            stats.rasters += 1;
            stats.pixels += (size.width.0 as u64) * (size.height.0 as u64);
            stats.rasterize += timings.rasterize;
            stats.convert += timings.convert;
            Some(cells.into())
        })
    }

    /// `vector` drawn into `target` as GPUI paths, once per target, if SVGs draw as paths, with
    /// what's outside the subset `svg_gpu` draws as rasters between them.
    pub fn parts(&mut self, vector: &Vector, target: Bounds<Pixels>) -> Option<Rc<[Part]>> {
        if !self.svg_paths {
            return None;
        }
        let bits = [target.origin.x, target.origin.y, target.size.width, target.size.height]
            .map(|v| f32::from(v).to_bits());
        let stats = &mut self.svg_stats;
        cached(&mut self.parts, self.frame, (vector.key, bits), || {
            let start = Instant::now();
            let part = |part| match part {
                svg_gpu::Part::Shape(shape) => Some(Part::Shape(shape)),
                svg_gpu::Part::Raster(nodes) => Some(Part::Raster(Vector {
                    key: svg_gpu::key(vector.tree.tree().size(), &nodes)?,
                    tree: Rc::new(vector.tree.only(nodes)),
                    ..vector.clone()
                })),
            };
            let parts = svg_gpu::parts(vector.tree.tree(), target)
                .and_then(|parts| parts.into_iter().map(part).collect());
            stats.build += start.elapsed();
            parts
        })
    }
}

/// Parses `markup` with `inherited` root attributes (each unless the root sets it), which only
/// inline markup has.
fn vector(
    svgs: &mut HashMap<u64, Cached<Result<Vector, String>>>,
    stats: &mut SvgStats,
    frame: u64,
    markup: &str,
    inherited: &[(&str, &str)],
    svg: &SvgRenderer,
) -> Result<Vector, String> {
    let mut hasher = DefaultHasher::new();
    (markup, inherited).hash(&mut hasher);
    let key = hasher.finish();
    let start = Instant::now();
    let mut parsed = false;
    let vector = cached(svgs, frame, key, || {
        parsed = true;
        let (markup, unknown_colors) = match inherited {
            [] => (Cow::Borrowed(markup), Vec::new()),
            _ => convert_colors(markup),
        };
        let root = root_tag(&markup).ok_or("no <svg> root element")?;
        let invalid = |e| format!("invalid SVG: {e}");
        let mut markup = Cow::Borrowed(&*markup);
        let mut own_size = None;
        let mut attributes = Size::default();
        let mut fit = aspect_ratio("");
        if !inherited.is_empty() {
            // As the JS runtime writes them.
            let attr = |name: &str| {
                let (_, value) = root.split_once(&format!(" {name}=\""))?;
                Some(value.split_once('"')?.0)
            };
            let missing: String = inherited
                .iter()
                .filter(|(name, _)| attr(name).is_none())
                .map(|(name, value)| format!(" {name}=\"{value}\""))
                .collect();
            let mut tag = root.replacen("<svg", &format!("<svg{missing}"), 1);
            let [width, height] = ["width", "height"].map(|name| attr(name).filter(|v| *v != "auto"));
            let percent = [width, height].into_iter().flatten().any(|v| v.ends_with('%'));
            if width.is_some() || height.is_some() {
                // usvg knows the units.
                let alone = format!("{}/>", tag.trim_end_matches('/'));
                let own = svg.parse_svg(alone.as_bytes()).map_err(invalid)?;
                let own = own.tree().size();
                let length = |value: &str, own: f32| match value.strip_suffix('%') {
                    Some(percent) => percent
                        .parse()
                        .map_or(px(own).into(), |p: f32| relative(p / 100.)),
                    None => px(own).into(),
                };
                attributes = size(
                    width.map(|v| length(v, own.width())),
                    height.map(|v| length(v, own.height())),
                );
                own_size = (!percent).then(|| size(own.width(), own.height()));
            }
            if attr("viewBox").is_some() {
                fit = aspect_ratio(attr("preserveAspectRatio").unwrap_or_default());
                // usvg fits the viewBox into `width` and `height` (percentages of the viewBox),
                // and the element would then fit that into its box. Without them the SVG is its
                // viewBox, fitted once.
                for name in ["width", "height"] {
                    tag = tag.replacen(&format!(" {name}=\""), &format!(" data-{name}=\""), 1);
                }
            } else if percent || width.is_some() != height.is_some() {
                // usvg's size is then the content's, which isn't fitted into anything.
                own_size = None;
                // CSS's size for what has none of its own.
                attributes.width.get_or_insert(px(300.).into());
                attributes.height.get_or_insert(px(150.).into());
                fit = (ObjectFit::None, [Offset::Fraction(0.); 2]);
            }
            markup = Cow::Owned(markup.replacen(root, &tag, 1));
        }
        let tree = svg.parse_svg(markup.as_bytes()).map_err(invalid)?;
        let drawn = tree.tree().size();
        let drawn = size(drawn.width(), drawn.height());
        Ok(Vector {
            key,
            tree: Rc::new(tree),
            size: own_size.unwrap_or(drawn),
            drawn,
            attributes,
            fit,
            unknown_colors: unknown_colors.into(),
        })
    });
    if parsed {
        stats.parses += 1;
        stats.parse += start.elapsed();
    }
    vector
}

/// Inline markup with the colors only `style` parses (`oklch()`, `red-500`) as `rgba()`, which
/// resvg does too, and the colors neither parses, as `<path> fill: value`.
fn convert_colors(markup: &str) -> (Cow<'_, str>, Vec<String>) {
    let mut converted = String::new();
    let mut copied = 0;
    let mut unknown = Vec::new();
    // The JS runtime escapes `<` and `>` in text and values, and `"` in values.
    for (tag, _) in markup.split('<').filter_map(|s| s.split_once('>')) {
        let element = tag.split([' ', '/']).next().unwrap_or_default();
        let mut color = |property: &str, value: &str| {
            let value = value.trim();
            // `url(#id) fallback`
            let color = match value.starts_with("url(") {
                true => value.split_once(')').map_or("", |(_, fallback)| fallback.trim()),
                false => value,
            };
            if !matches!(
                property,
                "fill" | "stroke" | "stop-color" | "flood-color" | "lighting-color" | "color"
            ) || (svgtypes::Paint::from_str(color).is_ok()
                // svgtypes takes `hsl(200 50 50)`, without `%`, as 100% of both.
                && (!color.starts_with("hsl") || color.contains('%')))
                // Nothing to convert, and an `<animate>`'s `fill` isn't a color.
                || matches!(color, "" | "initial" | "freeze" | "remove")
            {
                return;
            }
            let Some(parsed) = css_color(color) else {
                unknown.push(format!("<{element}> {property}: {value}"));
                return;
            };
            let start = color.as_ptr() as usize - markup.as_ptr() as usize;
            converted += &markup[copied..start];
            converted += &rgba(parsed);
            copied = start + color.len();
        };
        let mut parts = tag.split('"');
        while let (Some(name), Some(value)) = (parts.next(), parts.next()) {
            let name = name.rsplit(' ').next().unwrap_or_default().trim_end_matches('=');
            if name != "style" {
                color(name, value);
                continue;
            }
            // Not at the `;` in `url(&quot;#id&quot;)`.
            let mut depth = 0;
            let declarations = value.split(|c| {
                depth += i32::from(c == '(') - i32::from(c == ')');
                c == ';' && depth == 0
            });
            for (property, value) in declarations.filter_map(|d| d.split_once(':')) {
                // Without a comment or `!important`.
                let value = value.split("/*").next().unwrap_or_default();
                color(property.trim(), value.split('!').next().unwrap_or_default());
            }
        }
    }
    if copied == 0 {
        return (Cow::Borrowed(markup), unknown);
    }
    converted += &markup[copied..];
    (Cow::Owned(converted), unknown)
}

/// A color as resvg parses it.
fn rgba(color: Hsla) -> String {
    let Rgba { r, g, b, a } = color.into();
    let [r, g, b] = [r, g, b].map(|c| (c * 255.).round() as u8);
    format!("rgba({r},{g},{b},{a})")
}

/// A `preserveAspectRatio` as the `object-fit` and `object-position` that draw the same.
fn aspect_ratio(value: &str) -> (ObjectFit, [Offset; 2]) {
    let fit = if value.contains("none") {
        ObjectFit::Fill
    } else if value.ends_with("slice") {
        ObjectFit::Cover
    } else {
        ObjectFit::Contain
    };
    let along = |min, max| match value {
        v if v.contains(min) => Offset::Fraction(0.),
        v if v.contains(max) => Offset::Fraction(1.),
        _ => Offset::Fraction(0.5),
    };
    (fit, [along("xMin", "xMax"), along("YMin", "YMax")])
}

/// The root `<svg …>` start tag.
fn root_tag(markup: &str) -> Option<&str> {
    let start = markup.find("<svg")?;
    let end = markup[start..].find('>')? + start;
    Some(&markup[start..end])
}

/// Decodes a raster image to straight-alpha BGRA (first frame of a GIF).
fn decode(bytes: &[u8]) -> Result<Media, String> {
    let image = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let mut pixels = image.into_rgba8();
    let (width, height) = pixels.dimensions();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let frame = ImageFrame::from_bgra(width, height, pixels.into_raw(), Default::default())
        .map_err(|e| e.to_string())?;
    Ok(Media::Raster(Arc::new(RenderImage::from_frames([frame]))))
}
