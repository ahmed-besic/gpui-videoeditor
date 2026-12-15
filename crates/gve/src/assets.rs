//! Fonts, images and SVGs. Everything loads synchronously and is cached, so a frame is complete
//! on its first draw and there's nothing to settle before capture.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::{Component, Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use anyhow::{Context as _, Result};
use gpui::{
    DevicePixels, Global, Hsla, ImageFrame, ParsedSvg, RenderImage, Rgba, SharedString, Size,
    SvgRenderer, SvgSize, size,
};

pub const SANS: &str = "IBM Plex Sans";
pub const SERIF: &str = "IBM Plex Serif";
pub const MONO: &str = "Lilex";

/// IBM Plex Sans and Lilex ship with GPUI; IBM Plex Serif and Plex Sans Bold are in `assets/fonts`.
/// All are under the SIL Open Font License.
const BUNDLED: &[&[u8]] = &[
    include_bytes!("../../../vendor/gpui/assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf"),
    include_bytes!("../../../vendor/gpui/assets/fonts/ibm-plex-sans/IBMPlexSans-Italic.ttf"),
    include_bytes!("../../../vendor/gpui/assets/fonts/ibm-plex-sans/IBMPlexSans-SemiBold.ttf"),
    include_bytes!(
        "../../../vendor/gpui/assets/fonts/ibm-plex-sans/IBMPlexSans-SemiBoldItalic.ttf"
    ),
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

/// The bundled fonts, then every `.ttf`/`.otf` in the project's `fonts/` folder (by name).
/// A file that isn't a font is skipped with a warning (GPUI would ignore it silently).
pub fn fonts(project: &Path) -> Result<Vec<Cow<'static, [u8]>>> {
    let mut fonts: Vec<_> = BUNDLED.iter().map(|f| Cow::Borrowed(*f)).collect();
    let dir = project.join("fonts");
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(fonts),
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    let mut paths = entries
        .map(|entry| Ok(entry?.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.retain(|p| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("ttf") || e.eq_ignore_ascii_case("otf"))
    });
    paths.sort();
    for path in paths {
        let font = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        match ttf_parser::Face::parse(&font, 0) {
            Ok(_) => fonts.push(Cow::Owned(font)),
            Err(e) => eprintln!(
                "warning: {}: not a usable font ({e}); skipped",
                path.display()
            ),
        }
    }
    Ok(fonts)
}

/// A decoded image or a parsed SVG, ready to paint.
#[derive(Clone)]
pub enum Media {
    Raster(Arc<RenderImage>),
    Vector(Vector),
}

#[derive(Clone)]
pub struct Vector {
    key: u64,
    tree: Rc<ParsedSvg>,
    /// The SVG's own size in CSS px.
    pub size: Size<f32>,
    /// The root has neither `width` nor `height`, so inline it fills its container's width
    /// (CSS), with `size` giving only the aspect ratio.
    pub fills_width: bool,
}

impl Media {
    /// Natural size in CSS px.
    pub fn size(&self) -> Size<f32> {
        match self {
            Media::Raster(image) => image.size(0).map(|d| i32::from(d) as f32),
            Media::Vector(vector) => vector.size,
        }
    }
}

/// Per-window asset caches. Entries unused for a whole frame are dropped, so animated SVG
/// markup or image sequences don't accumulate (GPUI frees atlas tiles of dropped images).
pub struct Assets {
    root: PathBuf,
    /// Registered font families (bundled and project).
    families: Vec<String>,
    frame: u64,
    files: HashMap<PathBuf, Cached<Result<Media, String>>>,
    svgs: HashMap<u64, Cached<Result<Vector, String>>>,
    rasters: HashMap<(u64, Size<DevicePixels>), Cached<Option<Arc<RenderImage>>>>,
    /// Diagnostics already printed; each prints once per run.
    reported: HashSet<String>,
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
    pub fn new(root: PathBuf, families: Vec<String>) -> Self {
        Self {
            root,
            families,
            frame: 0,
            files: HashMap::new(),
            svgs: HashMap::new(),
            rasters: HashMap::new(),
            reported: HashSet::new(),
        }
    }

    /// Prints `line` to stderr unless `key` was reported before.
    pub fn report(&mut self, key: String, line: impl FnOnce() -> String) {
        if self.reported.insert(key) {
            eprintln!("{}", line());
        }
    }

    /// Drops what the previous frame didn't use.
    pub fn begin_frame(&mut self) {
        let last = self.frame;
        self.frame += 1;
        self.files.retain(|_, e| e.used >= last);
        self.svgs.retain(|_, e| e.used >= last);
        self.rasters.retain(|_, e| e.used >= last);
    }

    /// The registered family for a CSS family name; the generic names map to the bundled fonts.
    pub fn family(&self, name: &str) -> Result<SharedString, String> {
        match name {
            "sans-serif" => return Ok(SANS.into()),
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
        let relative = Path::new(src);
        if !relative
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err(format!(
                "src '{src}' must be a path inside the project folder"
            ));
        }
        let path = self.root.join(relative);
        let frame = self.frame;
        let svgs = &mut self.svgs;
        cached(&mut self.files, frame, path.clone(), || {
            let bytes = fs::read(&path).map_err(|e| format!("can't read {src}: {e}"))?;
            let is_svg = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
            if is_svg {
                let markup = String::from_utf8(bytes).map_err(|_| format!("{src} isn't UTF-8"))?;
                return vector(svgs, frame, &markup, &[], svg).map(Media::Vector);
            }
            decode(&bytes).map_err(|e| format!("can't decode {src}: {e}"))
        })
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
        let Rgba { r, g, b, a } = color.into();
        let [r, g, b] = [r, g, b].map(|c| (c * 255.).round() as u8);
        let color = format!("rgba({r},{g},{b},{a})");
        let inherited = [("font-family", family), ("color", color.as_str())];
        vector(&mut self.svgs, self.frame, markup, &inherited, svg)
    }

    /// `vector` rasterized at exactly `size` device pixels, once per size.
    pub fn raster(
        &mut self,
        vector: &Vector,
        size: Size<DevicePixels>,
        svg: &SvgRenderer,
    ) -> Option<Arc<RenderImage>> {
        cached(&mut self.rasters, self.frame, (vector.key, size), || {
            svg.render_parsed(&vector.tree, SvgSize::ExactSize(size))
                .ok()
        })
    }
}

/// Parses `markup` with `inherited` root attributes (each unless the root sets it).
fn vector(
    svgs: &mut HashMap<u64, Cached<Result<Vector, String>>>,
    frame: u64,
    markup: &str,
    inherited: &[(&str, &str)],
    svg: &SvgRenderer,
) -> Result<Vector, String> {
    let mut hasher = DefaultHasher::new();
    (markup, inherited).hash(&mut hasher);
    let key = hasher.finish();
    cached(svgs, frame, key, || {
        let root = root_tag(markup).ok_or("no <svg> root element")?;
        let has = |name: &str| {
            root.split_whitespace()
                .any(|attr| attr.starts_with(name) && attr[name.len()..].starts_with('='))
        };
        let mut markup = Cow::Borrowed(markup);
        let missing: String = inherited
            .iter()
            .filter(|(name, _)| !has(name))
            .map(|(name, value)| format!(" {name}=\"{value}\""))
            .collect();
        if !missing.is_empty() {
            let at = markup.find("<svg").map_or(0, |i| i + "<svg".len());
            markup.to_mut().insert_str(at, &missing);
        }
        // GPUI's parsed tree hides its size (reading it needs a vendored GPUI getter); a
        // font-less usvg parse reads it cheaply.
        let tree = usvg::Tree::from_data(
            markup.as_bytes(),
            &usvg::Options::default(),
            &usvg::Resolvers::default(),
        )
        .map_err(|e| format!("invalid SVG: {e}"))?;
        let size = size(tree.size().width(), tree.size().height());
        let tree = svg
            .parse_svg(markup.as_bytes())
            .map_err(|e| format!("invalid SVG: {e}"))?;
        Ok(Vector {
            key,
            tree: Rc::new(tree),
            size,
            fills_width: !has("width") && !has("height"),
        })
    })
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
