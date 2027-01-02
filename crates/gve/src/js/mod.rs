//! Runs a scene in QuickJS: oxc-transpiled modules from the project folder, npm packages from
//! its `node_modules` (ES modules as is, CommonJS through a small `require`), the embedded `gve`
//! library, a deterministic host, and errors mapped back to the original sources.

mod packages;
#[cfg(test)]
mod tests;
mod transpile;

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    fs,
    path::{Component, Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow, ensure};
use rquickjs::{
    Atom, CatchResultExt, CaughtError, Context, Ctx, Exception, Function, JsLifetime, Module,
    Object, Persistent, Runtime, Type, Value,
    context::EvalOptions,
    loader::{ImportAttributes, Loader, Resolver},
    module::Declared,
};
use serde::Deserialize;

use packages::{Cache, Kind};
use transpile::{
    CommonJsExports, MATHJAX, Transpiled, code_frame, is_module, library_contains, library_get,
    transpile,
};
pub use transpile::{declarations, library_module};

use crate::{
    assets::{About, Warning},
    tree::{Element, Kind as ElementKind, Node, Source},
    watched::Watched,
};

/// The scene's `meta` export.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Meta {
    pub width: u32,
    pub height: u32,
    /// May be fractional (29.97). Frame `i` is at `t = i / fps`.
    pub fps: f64,
    /// Seconds.
    pub duration: f64,
    /// `motionBlur: { samples, shutter }`, for `gve render` and `gve frame`.
    #[serde(rename = "motionBlur")]
    pub motion_blur: Option<crate::render::MotionBlur>,
}

impl Meta {
    /// Number of frames with `t = i / fps < duration`.
    pub fn total_frames(&self) -> u32 {
        (self.duration * self.fps - 1e-6).ceil() as u32
    }

    /// Fails if `t`, given as the option `flag`, isn't inside the video.
    pub fn ensure_inside(&self, flag: &str, t: f64) -> Result<()> {
        ensure!(
            t < self.duration,
            "{flag} {t}s is past the end: the video is {}s long (meta.duration)",
            self.duration
        );
        Ok(())
    }

    fn validate(self) -> Result<Self> {
        ensure!(
            self.width > 0 && self.height > 0,
            "meta.width and meta.height must be positive"
        );
        ensure!(
            self.fps.is_finite() && self.fps > 0.0,
            "meta.fps must be a positive number"
        );
        ensure!(
            self.duration.is_finite() && self.duration > 0.0,
            "meta.duration must be a positive number of seconds"
        );
        if let Some(blur) = self.motion_blur {
            blur.validate().context("meta.motionBlur")?;
        }
        Ok(self)
    }
}

/// Wall-clock budget for loading the scene and for each frame; stops infinite loops.
const BUDGET: Duration = Duration::from_secs(2);
/// Loading big packages (mathjs) takes about a second here; slower machines get room.
const LOAD_BUDGET: Duration = Duration::from_secs(10);
const MEMORY_LIMIT_MB: usize = 512;

pub struct Scene {
    pub meta: Meta,
    modules: Modules,
    /// When the running JS gets interrupted; `None` between calls.
    deadline: Rc<Cell<Option<Instant>>>,
    /// Prop names already warned about as dropped (functions/symbols); once per prop per scene.
    dropped_props: RefCell<HashSet<String>>,
    /// When set (`gve check`), dropped-prop warnings collect here instead of printing to stderr.
    collected_warnings: RefCell<Option<Vec<Warning>>>,
    // Field order matters: persistent values, then the context, drop before the runtime.
    frame: Persistent<Function<'static>>,
    component: Persistent<Function<'static>>,
    video: Persistent<Object<'static>>,
    context: Context,
    _runtime: Runtime,
}

impl Scene {
    /// Loads a scene module (`.tsx`, `.ts`, `.jsx` or `.js`). Its folder is the project root:
    /// imports can't leave it.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        Self::open(path.as_ref(), false, Rc::default())
    }

    /// `load`, noting in `watched` the project files it reads or can't find, even if it fails.
    pub fn load_watched(path: &Path, watched: Rc<RefCell<Watched>>) -> Result<Self> {
        Self::open(path, false, watched)
    }

    /// `load`, with each element's `source` filled in: for reports, as it costs time per element.
    pub fn load_with_sources(path: impl AsRef<Path>) -> Result<Self> {
        Self::open(path.as_ref(), true, Rc::default())
    }

    fn open(path: &Path, sources: bool, watched: Rc<RefCell<Watched>>) -> Result<Self> {
        let file = path
            .file_name()
            .and_then(|f| f.to_str())
            .with_context(|| format!("{}: not a UTF-8 file name", path.display()))?;
        let root = path.parent().unwrap_or(Path::new("")).to_path_buf();
        let real_root = fs::canonicalize(if root.as_os_str().is_empty() {
            Path::new(".")
        } else {
            &root
        })
        .with_context(|| format!("{}: can't open the project folder", path.display()))?;
        let modules = Modules(Rc::new(ModuleSet {
            root,
            real_root,
            sources,
            loaded: RefCell::default(),
            watched,
            error: RefCell::default(),
        }));
        let runtime = Runtime::new()?;
        runtime.set_loader(modules.clone(), modules.clone());
        runtime.set_memory_limit(MEMORY_LIMIT_MB << 20);
        let deadline = Rc::new(Cell::new(None));
        let interrupt = deadline.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || {
            interrupt
                .get()
                .is_some_and(|d: Instant| Instant::now() >= d)
        })));
        let context = Context::full(&runtime)?;
        let (meta, frame, component, video) = context.with(|ctx| -> Result<_> {
            let print = Function::new(ctx.clone(), |line: String| eprintln!("[scene] {line}"))?;
            ctx.globals().set("__gve_print", print)?;
            // What bundlers inline for packages that check it; the rest of Node's `process`
            // stays missing.
            ctx.eval::<(), _>(
                "globalThis.process = Object.freeze({ env: Object.freeze({ NODE_ENV: \"production\" }) });",
            )?;
            install_require(&ctx, &modules)?;
            // The host module goes first, so determinism is in place before scene code (and
            // packages, CommonJS included: they run where they're imported) runs.
            let entry = format!(
                "import {{ frameNode }} from \"gve/host\";\nimport * as scene from {};\nexport {{ frameNode, scene }};\n",
                serde_json::to_string(&format!("./{file}"))?
            );
            let entry_name = modules.0.root.join("<gve>").to_string_lossy().into_owned();
            let module = budgeted(&deadline, LOAD_BUDGET, || {
                Module::declare(ctx.clone(), entry_name, entry)
                    .and_then(Module::eval)
                    .and_then(|(module, done)| done.finish::<()>().map(|()| module))
                    .catch(&ctx)
            })
            .map_err(|(e, overran)| match modules.0.error.take() {
                // Resolve/load failures reach QuickJS as generic errors; report the original.
                Some(message) => anyhow!(message),
                None if overran => anyhow!(
                    "loading {} took longer than {}s: infinite loop?",
                    path.display(),
                    LOAD_BUDGET.as_secs()
                ),
                None => modules.failure(e, false, &format!("loading {}", path.display())),
            })?;
            let scene: Object = module.get("scene")?;
            let component = scene
                .get::<_, Value>("default")?
                .into_function()
                .with_context(|| format!("{}: the default export must be a component function", path.display()))?;
            let meta = ctx
                .json_stringify(scene.get::<_, Value>("meta")?)?
                .with_context(|| format!("{}: missing `export const meta = {{ width, height, fps, duration }}`", path.display()))?
                .to_string()?;
            let meta = serde_json::from_str::<Meta>(&meta)
                .map_err(anyhow::Error::from)
                .and_then(Meta::validate)
                .with_context(|| format!("{}: invalid meta {meta}", path.display()))?;
            let video = Object::new(ctx.clone())?;
            video.set("width", meta.width)?;
            video.set("height", meta.height)?;
            video.set("fps", meta.fps)?;
            video.set("duration", meta.duration)?;
            let frame: Function = module.get("frameNode")?;
            Ok((
                meta,
                Persistent::save(&ctx, frame),
                Persistent::save(&ctx, component),
                Persistent::save(&ctx, video),
            ))
        })?;
        Ok(Self {
            meta,
            modules,
            deadline,
            dropped_props: RefCell::default(),
            collected_warnings: RefCell::default(),
            frame,
            component,
            video,
            context,
            _runtime: runtime,
        })
    }

    /// Collects decode warnings (dropped function/symbol props) for `take_warnings` instead of
    /// printing them to stderr.
    pub fn collect_warnings(&self) {
        *self.collected_warnings.borrow_mut() = Some(Vec::new());
    }

    /// Warnings collected since the last call.
    pub fn take_warnings(&self) -> Vec<Warning> {
        self.collected_warnings
            .borrow_mut()
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// Renders the scene at `t` seconds into its node tree.
    pub fn frame(&self, t: f64) -> Result<Node> {
        self.subframe(t, t)
    }

    /// Renders the scene at `t` seconds as part of the output frame at `frame_t`: a motion blur
    /// subframe. What's active (sequences, loops, transitions) follows `frame_t`.
    pub fn subframe(&self, t: f64, frame_t: f64) -> Result<Node> {
        self.context.with(|ctx| {
            let frame = self.frame.clone().restore(&ctx)?;
            let component = self.component.clone().restore(&ctx)?;
            let video = self.video.clone().restore(&ctx)?;
            let value: Value = budgeted(&self.deadline, BUDGET, || {
                frame.call((component, t, video, frame_t)).catch(&ctx)
            })
            .map_err(|(e, overran)| self.modules.failure(e, overran, &format!("frame(t={t})")))?;
            let atoms = NodeAtoms::new(&ctx)?;
            let mut warn = |tag: &str, prop: &str, source: &Source| {
                if !self.dropped_props.borrow_mut().insert(prop.to_owned()) {
                    return;
                }
                let at = format!("<{tag} {prop}>");
                let message =
                    format!("{at}: event handlers and refs do nothing in a video; dropped");
                match &mut *self.collected_warnings.borrow_mut() {
                    Some(warnings) => warnings.push(Warning {
                        about: About::Style,
                        at,
                        source: source.0.clone(),
                        message,
                    }),
                    None => eprintln!("warning: {message}"),
                }
            };
            decode_node(&ctx, value, &atoms, &mut warn)
                .with_context(|| format!("rendering t={t}s: invalid node tree"))
        })
    }
}

/// Pre-interned QuickJS property atoms for decoding the node tree without JSON serialization.
pub(crate) struct NodeAtoms<'js> {
    r#type: Atom<'js>,
    props: Atom<'js>,
    children: Atom<'js>,
    class: Atom<'js>,
    style: Atom<'js>,
    id: Atom<'js>,
    src: Atom<'js>,
    markup: Atom<'js>,
    time: Atom<'js>,
    rate: Atom<'js>,
    volume: Atom<'js>,
    muted: Atom<'js>,
    key: Atom<'js>,
    name: Atom<'js>,
    from: Atom<'js>,
    duration: Atom<'js>,
    exiting: Atom<'js>,
    source: Atom<'js>,
}

impl<'js> NodeAtoms<'js> {
    pub(crate) fn new(ctx: &Ctx<'js>) -> rquickjs::Result<Self> {
        Ok(Self {
            r#type: Atom::from_str(ctx.clone(), "type")?,
            props: Atom::from_str(ctx.clone(), "props")?,
            children: Atom::from_str(ctx.clone(), "children")?,
            class: Atom::from_str(ctx.clone(), "class")?,
            style: Atom::from_str(ctx.clone(), "style")?,
            id: Atom::from_str(ctx.clone(), "id")?,
            src: Atom::from_str(ctx.clone(), "src")?,
            markup: Atom::from_str(ctx.clone(), "markup")?,
            time: Atom::from_str(ctx.clone(), "time")?,
            rate: Atom::from_str(ctx.clone(), "rate")?,
            volume: Atom::from_str(ctx.clone(), "volume")?,
            muted: Atom::from_str(ctx.clone(), "muted")?,
            key: Atom::from_str(ctx.clone(), "key")?,
            name: Atom::from_str(ctx.clone(), "name")?,
            from: Atom::from_str(ctx.clone(), "from")?,
            duration: Atom::from_str(ctx.clone(), "duration")?,
            exiting: Atom::from_str(ctx.clone(), "exiting")?,
            source: Atom::from_str(ctx.clone(), "source")?,
        })
    }
}

pub(crate) fn decode_node<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
    a: &NodeAtoms<'js>,
    on_dropped_prop: &mut impl FnMut(&str, &str, &Source),
) -> Result<Node> {
    if value.type_of() == Type::String {
        return Ok(Node::Text(value.into_string().unwrap().to_string()?));
    }
    let obj = value
        .into_object()
        .ok_or_else(|| anyhow!("expected a string or an element"))?;
    let tag_val: Value = obj.get(a.r#type.clone())?;
    let tag = tag_val
        .into_string()
        .ok_or_else(|| anyhow!("element missing string `type`"))?
        .to_string()?;
    let source = Source(obj.get(a.source.clone())?);

    let mut class = String::new();
    let mut style = serde_json::Map::new();
    let mut id: Option<String> = None;

    let mut src: Option<String> = None;
    let mut markup: Option<String> = None;
    let mut time: Option<f64> = None;
    let mut rate: Option<f64> = None;
    let mut volume: Option<f64> = None;
    let mut muted: Option<bool> = None;
    let mut key: Option<String> = None;
    let mut name: Option<String> = None;
    let mut from: Option<f64> = None;
    let mut duration: Option<f64> = None;
    let mut exiting = false;

    let props_val: Value = obj.get(a.props.clone())?;
    if !props_val.is_undefined() {
        let props = props_val
            .into_object()
            .ok_or_else(|| anyhow!("<{tag}>: `props` must be an object"))?;
        for entry in props.props::<Atom<'js>, Value<'js>>() {
            let (prop, val) = entry?;
            if val.is_undefined() {
                continue;
            }
            if matches!(val.type_of(), Type::Function | Type::Symbol) {
                let prop_name = prop.to_string()?;
                on_dropped_prop(&tag, &prop_name, &source);
                continue;
            }
            if prop == a.class {
                class = val
                    .into_string()
                    .ok_or_else(|| anyhow!("<{tag}>: `class` must be a string"))?
                    .to_string()?;
            } else if prop == a.style {
                style = decode_style(ctx, val, &tag)?;
            } else if prop == a.id {
                if !val.is_null() {
                    id = Some(
                        val.into_string()
                            .ok_or_else(|| anyhow!("<{tag}>: `id` must be a string"))?
                            .to_string()?,
                    );
                }
            } else if prop == a.src && matches!(tag.as_str(), "img" | "video" | "audio") {
                src = Some(expect_string(val, &tag, "src")?);
            } else if prop == a.markup && tag == "svg" {
                markup = Some(expect_string(val, &tag, "markup")?);
            } else if prop == a.time && matches!(tag.as_str(), "video" | "audio") {
                time = Some(expect_f64(val, &tag, "time")?);
            } else if prop == a.rate && matches!(tag.as_str(), "video" | "audio") {
                rate = Some(expect_f64(val, &tag, "rate")?);
            } else if prop == a.volume && matches!(tag.as_str(), "video" | "audio") {
                volume = Some(expect_f64(val, &tag, "volume")?);
            } else if prop == a.muted && tag == "video" {
                muted = Some(
                    val.as_bool()
                        .ok_or_else(|| anyhow!("<{tag}>: `muted` must be a boolean"))?,
                );
            } else if prop == a.key && matches!(tag.as_str(), "video" | "audio") {
                key = Some(expect_string(val, &tag, "key")?);
            } else if prop == a.name && tag == "sequence" {
                name = Some(expect_string(val, &tag, "name")?);
            } else if prop == a.from && tag == "sequence" {
                from = Some(expect_f64(val, &tag, "from")?);
            } else if prop == a.duration && tag == "sequence" {
                duration = Some(expect_f64(val, &tag, "duration")?);
            } else if prop == a.exiting && tag == "sequence" {
                exiting = val
                    .as_bool()
                    .ok_or_else(|| anyhow!("<{tag}>: `exiting` must be a boolean"))?;
            } else {
                let prop_name = prop.to_string()?;
                return Err(anyhow!("<{tag}>: unknown field `{prop_name}`"));
            }
        }
    }

    let missing = |field: &str| anyhow!("<{tag}>: missing field `{field}`");
    let kind = match tag.as_str() {
        "div" => ElementKind::Div {},
        "span" => ElementKind::Span {},
        "img" => ElementKind::Img {
            src: src.ok_or_else(|| missing("src"))?,
        },
        "svg" => ElementKind::Svg {
            markup: markup.ok_or_else(|| missing("markup"))?,
        },
        "video" => ElementKind::Video {
            src: src.ok_or_else(|| missing("src"))?,
            time: time.ok_or_else(|| missing("time"))?,
            rate: rate.ok_or_else(|| missing("rate"))?,
            volume: volume.ok_or_else(|| missing("volume"))?,
            muted: muted.ok_or_else(|| missing("muted"))?,
            key: key.ok_or_else(|| missing("key"))?,
        },
        "audio" => ElementKind::Audio {
            src: src.ok_or_else(|| missing("src"))?,
            time: time.ok_or_else(|| missing("time"))?,
            rate: rate.ok_or_else(|| missing("rate"))?,
            volume: volume.ok_or_else(|| missing("volume"))?,
            key: key.ok_or_else(|| missing("key"))?,
        },
        "sequence" => ElementKind::Sequence {
            name: name.ok_or_else(|| missing("name"))?,
            from: from.ok_or_else(|| missing("from"))?,
            duration: duration.ok_or_else(|| missing("duration"))?,
            exiting,
        },
        _ => return Err(anyhow!("<{tag}>: unknown variant `{tag}`")),
    };

    let children_val: Value = obj.get(a.children.clone())?;
    let children = if children_val.is_undefined() {
        Vec::new()
    } else {
        let arr = children_val
            .into_array()
            .ok_or_else(|| anyhow!("<{tag}>: `children` must be an array"))?;
        let len = arr.len();
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            out.push(decode_node(ctx, arr.get(i)?, a, on_dropped_prop)?);
        }
        out
    };

    Ok(Node::Element(Element {
        kind,
        class,
        style,
        id,
        children,
        source,
    }))
}

fn expect_string<'js>(val: Value<'js>, tag: &str, field: &str) -> Result<String> {
    Ok(val
        .into_string()
        .ok_or_else(|| anyhow!("<{tag}>: `{field}` must be a string"))?
        .to_string()?)
}

fn expect_f64<'js>(val: Value<'js>, tag: &str, field: &str) -> Result<f64> {
    val.as_number()
        .filter(|n| n.is_finite())
        .ok_or_else(|| anyhow!("<{tag}>: `{field}` must be a finite number"))
}

fn decode_style<'js>(
    ctx: &Ctx<'js>,
    val: Value<'js>,
    tag: &str,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    let obj = val
        .into_object()
        .ok_or_else(|| anyhow!("<{tag}>: `style` must be an object"))?;
    let mut map = serde_json::Map::new();
    for entry in obj.props::<String, Value<'js>>() {
        let (k, v) = entry?;
        if v.is_undefined() {
            continue;
        }
        let json = match v.type_of() {
            Type::Int => serde_json::Value::Number(v.as_int().unwrap().into()),
            Type::Float => {
                let f = v.as_float().unwrap();
                if f.is_finite()
                    && f.fract() == 0.0
                    && f >= i64::MIN as f64
                    && f <= i64::MAX as f64
                {
                    serde_json::Value::Number((f as i64).into())
                } else {
                    serde_json::Number::from_f64(f)
                        .map_or(serde_json::Value::Null, serde_json::Value::Number)
                }
            }
            Type::String => serde_json::Value::String(v.into_string().unwrap().to_string()?),
            Type::Bool => serde_json::Value::Bool(v.as_bool().unwrap()),
            Type::Null => serde_json::Value::Null,
            Type::BigInt => {
                return Err(anyhow!(
                    "<{tag}>: style.{k}: BigInt values aren't supported in style"
                ));
            }
            _ => match ctx.json_stringify(v).catch(ctx) {
                Ok(Some(s)) => serde_json::from_str(&s.to_string()?)?,
                Ok(None) => continue,
                Err(e) => return Err(anyhow!("<{tag}>: style.{k}: {e}")),
            },
        };
        map.insert(k, json);
    }
    Ok(map)
}

/// Resolves and loads one scene's modules: project files under `root`, and the `gve` library.
#[derive(Clone)]
struct Modules(Rc<ModuleSet>);

struct ModuleSet {
    root: PathBuf,
    /// `root` with symlinks resolved: every imported file must be inside it. Module names are
    /// `root` joined with the path relative to it, symlinks resolved.
    real_root: PathBuf,
    /// Compile the project's JSX to say where it is (packages' and the library's doesn't).
    sources: bool,
    /// The files modules were loaded from, for mapping errors back to their sources.
    loaded: RefCell<HashMap<String, Arc<File>>>,
    /// Files this scene imports, and those that would do for an import instead.
    watched: Rc<RefCell<Watched>>,
    /// The first resolve/load failure, reported as is (QuickJS only sees a generic error).
    error: RefCell<Option<String>>,
}

const EXTENSIONS: [&str; 6] = ["tsx", "ts", "jsx", "js", "mjs", "cjs"];
/// Imported as a default-exported string (subtitles, data, copy).
const TEXT_EXTENSIONS: [&str; 5] = ["srt", "vtt", "txt", "csv", "md"];

/// A project or package file, read and prepared once per process (again when it changes).
enum File {
    /// An ES module: transpiled, or a package's own JavaScript as is.
    Module(Transpiled),
    /// A CommonJS module: its source and what it exports, found statically.
    CommonJs {
        source: String,
        exports: CommonJsExports,
    },
    Json(String),
    /// Imported as a default-exported string.
    Text(String),
}

/// Without and with `ModuleSet::sources`.
static FILES: [Cache<File>; 2] = [Cache::new(), Cache::new()];

impl Modules {
    fn resolve_name(&self, base: &str, name: &str, kind: Kind) -> Result<String, String> {
        let library = |file: String| {
            let module = format!("gve:{file}");
            library_contains(&module)
                .then_some(module)
                .ok_or_else(|| format!("there's no module \"{name}\""))
        };
        if name == "gve" {
            return library("index.ts".into());
        }
        if name == "gve/jsx-dev-runtime" {
            return library("jsx-runtime.ts".into());
        }
        if let Some(sub) = name.strip_prefix("gve/") {
            return library(format!("{sub}.ts"));
        }
        if base.starts_with("gve:") {
            return library(name.trim_start_matches("./").into());
        }
        if name.starts_with('/') {
            return Err(format!(
                "{base}: can't import \"{name}\": use a path relative to the importing file"
            ));
        }
        let root = &self.0.root;
        let dir = Path::new(base)
            .strip_prefix(root)
            .ok()
            .and_then(Path::parent)
            .unwrap_or(Path::new(""));
        let outside =
            || format!("{base}: can't import \"{name}\": it's outside the project folder");
        let file =
            if matches!(name, "." | "..") || name.starts_with("./") || name.starts_with("../") {
                let file = normalize(&dir.join(name)).ok_or_else(outside)?;
                self.find(&root.join(file))
                    .ok_or_else(|| format!("{base}: can't find \"{name}\""))?
            } else {
                self.package(base, dir, name, kind)?
            };
        // Symlinks (pnpm's `node_modules`) are followed, but only to files inside the project.
        let real = fs::canonicalize(&file).map_err(|_| outside())?;
        let relative = real
            .strip_prefix(&self.0.real_root)
            .map_err(|_| outside())?;
        Ok(root.join(relative).to_string_lossy().into_owned())
    }

    /// `probe`, noting the file it finds and every one that would have come first. An installed
    /// package can have hundreds of files, so those are noted only until the scene loads: one may
    /// be half-written. A workspace package is a link to files outside `node_modules`.
    fn find(&self, file: &Path) -> Option<PathBuf> {
        let found = probe(file);
        let real = found.as_ref().and_then(|found| fs::canonicalize(found).ok());
        let installed = |real: &PathBuf| {
            let inside = real.strip_prefix(&self.0.real_root).unwrap_or(real);
            inside.components().any(|c| c.as_os_str() == "node_modules")
        };
        let mut watched = self.0.watched.borrow_mut();
        if let (Some(found), true) = (&found, real.as_ref().is_some_and(installed)) {
            watched.add_until_loaded(found);
            return Some(found.clone());
        }
        let first = as_file(file)
            .chain([file.join("package.json")])
            .chain(as_index(file))
            .take_while(|candidate| Some(candidate) != found.as_ref());
        first.chain(found.clone()).for_each(|file| watched.add(&file));
        found
    }

    /// The file a bare specifier names, from the nearest `node_modules` at or above the
    /// importing file's folder, up to the project folder.
    fn package(&self, base: &str, dir: &Path, name: &str, kind: Kind) -> Result<PathBuf, String> {
        let needs = || {
            let who = packages::owner(base).unwrap_or(base);
            format!(
                "{base}: GVE scenes run without Node or a browser: {who} needs \"{name}\"; use a DOM-free package"
            )
        };
        if name.starts_with("node:") {
            return Err(needs());
        }
        // Each package.json looked for: installing or updating a package changes it.
        let note = |dir: &PathBuf| self.0.watched.borrow_mut().add(&dir.join("package.json"));
        let cant = |why: String| format!("{base}: can't import \"{name}\": {why}");
        if name.starts_with('#') {
            // The package.json `imports` of the importing file's package (or the project).
            let scope = dir
                .ancestors()
                .map(|dir| self.0.root.join(dir))
                .inspect(note)
                .find(|dir| dir.join("package.json").is_file())
                .ok_or_else(|| cant("there's no package.json above it with \"imports\"".into()))?;
            let target = packages::import(&scope, name, kind).map_err(cant)?;
            if target.starts_with('#') {
                return Err(cant(format!("it maps to another import, \"{target}\"")));
            }
            if !target.starts_with("./") {
                return self.package(base, dir, &target, kind);
            }
            let file = packages::inside(&scope, &target)
                .ok_or_else(|| cant(format!("it maps to \"{target}\", outside its package")))?;
            return self
                .find(&file)
                .ok_or_else(|| cant(format!("{} doesn't exist", file.display())));
        }
        let (package, subpath) =
            packages::split(name).ok_or_else(|| format!("{base}: can't import \"{name}\""))?;
        let Some(dir) = dir
            .ancestors()
            .filter(|dir| !dir.ends_with("node_modules"))
            .map(|dir| self.0.root.join(dir).join("node_modules").join(package))
            .inspect(note)
            .find(|dir| dir.is_dir())
        else {
            return Err(if packages::is_builtin(package) {
                needs()
            } else {
                format!(
                    "{base}: can't find the package \"{package}\": run `npm install {package}` in the project folder"
                )
            });
        };
        let entry = packages::entry(&dir, &subpath, kind).map_err(cant)?;
        self.find(&entry)
            .ok_or_else(|| cant(format!("{} doesn't exist", entry.display())))
    }

    /// A module's file, read and prepared (cached per process).
    fn file(&self, name: &str) -> Result<Arc<File>, String> {
        let path = Path::new(name);
        // Extensions match case-insensitively (`NOTES.TXT`, `Title.TSX`).
        let ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let ext = ext.as_str();
        if ext != "json" && !TEXT_EXTENSIONS.contains(&ext) && !EXTENSIONS.contains(&ext) {
            return Err(format!(
                "{name}: can't import a .{ext} file; import code (.{}), .json or text (.{})",
                EXTENSIONS.join(", ."),
                TEXT_EXTENSIONS.join(", .")
            ));
        }
        let in_package = path.components().any(|c| c.as_os_str() == "node_modules");
        let real = path.strip_prefix(&self.0.root).map_or_else(
            |_| path.to_path_buf(),
            |relative| self.0.real_root.join(relative),
        );
        let common_js = |source: String| {
            // A `#!` line becomes a comment, keeping line numbers.
            let source = match source.strip_prefix("#!") {
                Some(rest) => format!("//{rest}"),
                None => source,
            };
            let exports = CommonJsExports::scan(&source);
            File::CommonJs { source, exports }
        };
        FILES[usize::from(self.0.sources)].get(&real, |source| {
            Ok(match ext {
                "json" => {
                    serde_json::from_str::<serde::de::IgnoredAny>(&source)
                        .map_err(|e| format!("{name}: {e}"))?;
                    File::Json(source)
                }
                "cjs" => common_js(source),
                // Packages' JavaScript runs as written. A `.js` file is an ES module under
                // `"type": "module"`, or when it has `import`/`export` (like bundlers decide).
                "mjs" if in_package => File::Module(Transpiled::verbatim(source)),
                "js" if in_package && (packages::is_module_scope(path) || is_module(&source)) => {
                    File::Module(Transpiled::verbatim(source))
                }
                "js" if in_package => common_js(source),
                ext if TEXT_EXTENSIONS.contains(&ext) => File::Text(source),
                _ => File::Module(transpile(name, &source, self.0.sources && !in_package)?),
            })
        })
    }

    /// A module's code, and whether it runs a CommonJS module (it needs `import.meta.require`).
    fn load_code(&self, name: &str) -> Result<(String, bool), String> {
        if let Some(module) = library_get(name) {
            return Ok((module.code.clone(), false));
        }
        let file = self.file(name)?;
        self.0.loaded.borrow_mut().insert(name.into(), file.clone());
        let common_js = matches!(&*file, File::CommonJs { .. });
        let code = match &*file {
            File::Module(module) => module.code.clone(),
            File::CommonJs { .. } => self.common_js(name),
            File::Json(json) => format!("export default {json};"),
            File::Text(text) => {
                let text = serde_json::to_string(text).map_err(|e| format!("{name}: {e}"))?;
                format!("export default {text};")
            }
        };
        Ok((code, common_js))
    }

    /// An ES module that runs a CommonJS module where it's imported (`import.meta.require`, set
    /// by the loader). `module.exports` is the default export (its `default` when it's a
    /// transpiled ES module marked `__esModule`, like bundlers do); the names a static scan
    /// finds are named exports.
    fn common_js(&self, name: &str) -> String {
        let mut names = Vec::new();
        self.exported_names(name, &mut Vec::new(), &mut names);
        names.retain(|name| {
            is_identifier(name) && !matches!(name.as_str(), "default" | "__esModule")
        });
        names.sort();
        names.dedup();
        let mut code = String::from(
            "const m = import.meta.require();\nexport default m != null && m.__esModule ? m.default : m;\n",
        );
        if !names.is_empty() {
            let list = |f: &dyn Fn(usize, &str) -> String| {
                names
                    .iter()
                    .enumerate()
                    .map(|(i, name)| f(i, name))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            code.push_str(&format!(
                "const {{ {} }} = m ?? {{}};\nexport {{ {} }};\n",
                list(&|i, name| format!("{name}: _{i}")),
                list(&|i, name| format!("_{i} as {name}"))
            ));
        }
        code
    }

    /// The names CommonJS module `name` exports, following its re-exports.
    fn exported_names(&self, name: &str, seen: &mut Vec<String>, names: &mut Vec<String>) {
        if seen.iter().any(|s| s == name) {
            return;
        }
        seen.push(name.into());
        let Ok(file) = self.file(name) else { return };
        let File::CommonJs { exports, .. } = &*file else {
            return;
        };
        names.extend(exports.names.iter().cloned());
        for specifier in &exports.reexports {
            if let Ok(target) = self.resolve_name(name, specifier, Kind::Require) {
                self.exported_names(&target, seen, names);
            }
        }
    }

    /// The loaded CommonJS module named in QuickJS's "Could not find export" error, if it's the
    /// only loaded module that fits. QuickJS cuts the name to 63 bytes, so `name` may be a prefix;
    /// counting every module (not just CommonJS) avoids blaming one when an ES module failed.
    fn common_js_missing(&self, export: &str, name: &str) -> Option<String> {
        let loaded = self.0.loaded.borrow();
        let mut fits = loaded.iter().filter(|(module, _)| module.starts_with(name));
        let (Some((module, file)), None) = (fits.next(), fits.next()) else {
            return None;
        };
        let File::CommonJs { .. } = &**file else {
            return None;
        };
        let mut names = Vec::new();
        self.exported_names(module, &mut Vec::new(), &mut names);
        (!names.iter().any(|n| n == export)).then(|| module.clone())
    }

    fn remember<T>(&self, result: Result<T, String>) -> Result<T, String> {
        result.inspect_err(|message| {
            self.0
                .error
                .borrow_mut()
                .get_or_insert_with(|| message.clone());
        })
    }

    fn with_module<R>(&self, name: &str, f: impl FnOnce(&Transpiled) -> R) -> Option<R> {
        match library_get(name) {
            Some(module) => Some(f(module)),
            None => self
                .0
                .loaded
                .borrow()
                .get(name)
                .and_then(|file| match &**file {
                    File::Module(module) => Some(f(module)),
                    _ => None,
                }),
        }
    }

    /// Explains a failed call: over budget, out of memory, or a JS error mapped to the sources.
    fn failure(&self, error: CaughtError, overran: bool, what: &str) -> anyhow::Error {
        if overran {
            return anyhow!("{what} exceeded {}s: infinite loop?", BUDGET.as_secs());
        }
        if error.to_string().contains("out of memory") {
            return anyhow!("{what} exceeded the {MEMORY_LIMIT_MB} MB memory limit");
        }
        self.error(error).context(what.to_string())
    }

    /// Turns a QuickJS error into one that points at original sources, with a code frame
    /// for the innermost frame in a project file.
    fn error(&self, error: CaughtError) -> anyhow::Error {
        let CaughtError::Exception(exception) = error else {
            return anyhow!("{error}");
        };
        let name = exception
            .get::<_, String>("name")
            .unwrap_or_else(|_| "Error".into());
        let text = exception.message().unwrap_or_default();
        let stack = exception.stack().unwrap_or_default();
        let mut message = format!("{name}: {text}");
        // A package that reaches for the DOM or Node (`window`, `document`, `process`, …).
        if name == "ReferenceError"
            && let Some(global) = text.strip_suffix(" is not defined")
            && let Some(package) = stack.lines().next().and_then(packages::owner)
        {
            message = format!(
                "GVE scenes run without Node or a browser: {package} needs `{global}`; use a DOM-free package\n{message}"
            );
        }
        // A named import the static scan of a CommonJS module didn't find.
        if let Some((export, module)) = text
            .strip_prefix("Could not find export '")
            .and_then(|rest| rest.split_once("' in module '"))
            .and_then(|(export, rest)| Some((export, rest.strip_suffix('\'')?)))
            && let Some(module) = self.common_js_missing(export, module)
        {
            message.push_str(&format!(
                "\n{module} is CommonJS and doesn't visibly export `{export}`: import its default export and read `{export}` from it"
            ));
        }
        let mut frame = None;
        for line in stack.lines() {
            let (mapped, location) = self.map_stack_line(line);
            match location {
                // Library frames below project code are the resolver's internals: noise.
                Some((file, ..)) if file.starts_with("gve:") && frame.is_some() => continue,
                Some((file, line, column)) if frame.is_none() && !file.starts_with("gve:") => {
                    frame = self.with_module(&file, |m| {
                        code_frame(&m.source, line as usize, column as usize)
                    });
                }
                _ => {}
            }
            message.push('\n');
            message.push_str(&mapped);
        }
        if let Some(frame) = frame {
            message.push_str("\n\n");
            message.push_str(&frame);
        }
        anyhow!(message)
    }

    /// Rewrites the `file:line:col` of one stack line (`at f (file:1:2)` or `at file:1:2`)
    /// to the original source position.
    fn map_stack_line(&self, line: &str) -> (String, Option<(String, u32, u32)>) {
        let (prefix, location, suffix) = match (line.rfind('('), line.find("at ")) {
            (Some(open), _) if line.ends_with(')') => {
                (&line[..=open], &line[open + 1..line.len() - 1], ")")
            }
            (_, Some(at)) => (&line[..at + 3], &line[at + 3..], ""),
            _ => return (line.into(), None),
        };
        let mut parts = location.rsplitn(3, ':');
        let (Some(column), Some(row), Some(file)) = (parts.next(), parts.next(), parts.next())
        else {
            return (line.into(), None);
        };
        let (Ok(row), Ok(column)) = (row.parse(), column.parse()) else {
            return (line.into(), None);
        };
        match self
            .with_module(file, |m| m.original(row, column))
            .flatten()
        {
            Some((row, column)) => (
                format!("{prefix}{file}:{row}:{column}{suffix}"),
                Some((file.into(), row, column)),
            ),
            None => (line.into(), None),
        }
    }
}

impl Resolver for Modules {
    fn resolve<'js>(
        &mut self,
        _: &Ctx<'js>,
        base: &str,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        self.remember(self.resolve_name(base, name, Kind::Import))
            .map_err(|message| rquickjs::Error::new_resolving_message(base, name, message))
    }
}

impl Loader for Modules {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js, Declared>> {
        if name == "gve:mathjax.js" {
            // SAFETY: the QuickJS this is built with wrote it.
            return unsafe { Module::load(ctx.clone(), MATHJAX) };
        }
        let (code, common_js) = self
            .remember(self.load_code(name))
            .map_err(|message| rquickjs::Error::new_loading_message(name, message))?;
        let module = Module::declare(ctx.clone(), name, code)?;
        if common_js {
            let name = name.to_string();
            let require = Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>| -> rquickjs::Result<Value<'js>> {
                    let load = ctx.userdata::<Require>().map(|require| require.0.clone());
                    let load = load.ok_or_else(|| {
                        Exception::throw_internal(&ctx, "the CommonJS runtime isn't installed")
                    })?;
                    load.call((name.clone(),))
                },
            )?;
            module.meta()?.set("require", require)?;
        }
        Ok(module)
    }
}

/// Runs CommonJS modules: `module`, `exports`, `require` (with `require.resolve`) for
/// relative and bare names, and `global`. The cache hands out partly filled `exports` in a
/// cycle, like Node; a module that throws is dropped from it.
const COMMON_JS: &str = r#"(resolve, compile) => {
  const cache = new Map();
  const load = (name) => {
    let module = cache.get(name);
    if (module) return module.exports;
    const require = (specifier) => load(resolve(name, specifier));
    require.resolve = (specifier) => resolve(name, specifier);
    module = { id: name, filename: name, exports: {}, loaded: false, require };
    cache.set(name, module);
    try {
      compile(name).call(module.exports, module.exports, require, module, name, name.slice(0, name.lastIndexOf("/")), globalThis);
    } catch (error) {
      cache.delete(name);
      throw error;
    }
    module.loaded = true;
    return module.exports;
  };
  return load;
}"#;

/// The CommonJS runtime's `load(name)`. Kept in the runtime's userdata, out of scene code's
/// reach: only the loader's CommonJS wrappers call it, through their `import.meta`.
struct Require<'js>(Function<'js>);

// SAFETY: `Require` holds nothing but a `'js` value.
unsafe impl<'js> JsLifetime<'js> for Require<'js> {
    type Changed<'to> = Require<'to>;
}

fn install_require<'js>(ctx: &Ctx<'js>, modules: &Modules) -> Result<()> {
    let resolver = modules.clone();
    let resolve = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, from: String, name: String| {
            resolver
                .resolve_name(&from, &name, Kind::Require)
                .map_err(|e| Exception::throw_message(&ctx, &e))
        },
    )?;
    let loader = modules.clone();
    let compile = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, name: String| -> rquickjs::Result<Function<'js>> {
            let throw = |message: String| Exception::throw_message(&ctx, &message);
            let file = loader.file(&name).map_err(throw)?;
            let body = match &*file {
                File::CommonJs { source, .. } => source.clone(),
                File::Json(json) => format!("module.exports = {json};"),
                File::Module(_) => return required_module(&ctx, &name),
                File::Text(_) => return Err(throw(format!("{name}: can't require() a text file"))),
            };
            let mut options = EvalOptions::default();
            options.strict = false;
            options.filename = Some(name);
            ctx.eval_with_options(
                format!(
                    "(function (exports, require, module, __filename, __dirname, global) {{{body}\n}})"
                ),
                options,
            )
        },
    )?;
    let make: Function = ctx.eval(COMMON_JS)?;
    let load: Function = make.call((resolve, compile))?;
    ctx.store_userdata(Require(load))
        .map_err(|_| anyhow!("the CommonJS runtime is already installed"))?;
    Ok(())
}

/// `require()` of an ES module: evaluates it now (or reuses it), and `module.exports` is its
/// namespace. So a package that's imported and required is one instance.
fn required_module<'js>(ctx: &Ctx<'js>, name: &str) -> rquickjs::Result<Function<'js>> {
    let file = Path::new(name)
        .file_name()
        .map(|file| file.to_string_lossy().into_owned())
        .unwrap_or_default();
    let specifier = serde_json::to_string(&format!("./{file}")).unwrap_or_default();
    let (module, done) = Module::declare(
        ctx.clone(),
        format!("{name}?require"),
        format!("import * as ns from {specifier};\nexport {{ ns }};\n"),
    )?
    .eval()?;
    done.finish::<()>()?;
    let namespace: Object = module.get("ns")?;
    let wrap: Function =
        ctx.eval("(ns) => function (exports, require, module) { module.exports = ns; }")?;
    wrap.call((namespace,))
}

/// `file` itself or with a code or `.json` extension, else the entry its package.json names
/// (`require("./lib")`), else its `index` file.
fn probe(file: &Path) -> Option<PathBuf> {
    let is_file = |candidate: &PathBuf| candidate.is_file();
    as_file(file)
        .find(is_file)
        .or_else(|| {
            let main = packages::folder_main(file)?;
            as_file(&main).chain(as_index(&main)).find(is_file)
        })
        .or_else(|| as_index(file).find(is_file))
}

/// `file`, then `file` with each extension an import may leave out.
fn as_file(file: &Path) -> impl Iterator<Item = PathBuf> {
    let with = |ext| {
        let mut path = file.as_os_str().to_owned();
        path.push(format!(".{ext}"));
        PathBuf::from(path)
    };
    std::iter::once(file.to_path_buf()).chain(EXTENSIONS.into_iter().chain(["json"]).map(with))
}

/// The files that can be folder `dir`'s index.
fn as_index(dir: &Path) -> impl Iterator<Item = PathBuf> {
    let extensions = EXTENSIONS.into_iter().chain(["json"]);
    extensions.map(|ext| dir.join(format!("index.{ext}")))
}

/// Whether `key` can be an export name: an identifier (reserved words are fine there).
fn is_identifier(key: &str) -> bool {
    let mut chars = key.chars();
    chars
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// Lexically resolves `.` and `..`; `None` if the path is absolute or climbs above its start.
fn normalize(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

/// Runs `f` under the time budget. On failure, also says whether the budget ran out.
fn budgeted<T, E>(
    deadline: &Cell<Option<Instant>>,
    budget: Duration,
    f: impl FnOnce() -> Result<T, E>,
) -> Result<T, (E, bool)> {
    let end = Instant::now() + budget;
    deadline.set(Some(end));
    let result = f();
    deadline.set(None);
    result.map_err(|e| (e, Instant::now() >= end))
}
