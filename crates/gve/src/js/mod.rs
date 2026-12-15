//! Runs a scene in QuickJS: oxc-transpiled modules from the project folder plus the embedded
//! `gve` library, a deterministic host, and errors mapped back to the original sources.

#[cfg(test)]
mod tests;
mod transpile;

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fs,
    path::{Component, Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow, ensure};
use rquickjs::{
    CatchResultExt, CaughtError, Context, Ctx, Function, Module, Object, Persistent, Runtime,
    Value,
    loader::{ImportAttributes, Loader, Resolver},
    module::Declared,
};
use serde::Deserialize;

#[allow(
    unused_imports,
    reason = "the CLI wires up gve.d.ts in a later milestone"
)]
pub use transpile::declarations;
use transpile::{LIBRARY, Transpiled, code_frame, transpile};

use crate::tree::Node;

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
}

impl Meta {
    /// Number of frames with `t = i / fps < duration`.
    pub fn total_frames(&self) -> u32 {
        (self.duration * self.fps - 1e-6).ceil() as u32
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
        Ok(self)
    }
}

/// Wall-clock budget for loading the scene and for each frame; stops infinite loops.
const BUDGET: Duration = Duration::from_secs(2);
const MEMORY_LIMIT_MB: usize = 512;

pub struct Scene {
    pub meta: Meta,
    modules: Modules,
    /// When the running JS gets interrupted; `None` between calls.
    deadline: Rc<Cell<Option<Instant>>>,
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
        let path = path.as_ref();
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
            loaded: RefCell::default(),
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
            // The host module goes first, so determinism is in place before scene code runs.
            let entry = format!(
                "import {{ frame }} from \"gve/host\";\nimport * as scene from {};\nexport {{ frame, scene }};\n",
                serde_json::to_string(&format!("./{file}"))?
            );
            let entry_name = modules.0.root.join("<gve>").to_string_lossy().into_owned();
            let module = budgeted(&deadline, || {
                Module::declare(ctx.clone(), entry_name, entry)
                    .and_then(Module::eval)
                    .and_then(|(module, done)| done.finish::<()>().map(|()| module))
                    .catch(&ctx)
            })
            .map_err(|(e, overran)| match modules.0.error.take() {
                // Resolve/load failures reach QuickJS as generic errors; report the original.
                Some(message) => anyhow!(message),
                None => modules.failure(e, overran, &format!("loading {}", path.display())),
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
            let frame: Function = module.get("frame")?;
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
            frame,
            component,
            video,
            context,
            _runtime: runtime,
        })
    }

    /// Renders the scene at `t` seconds into its node tree.
    pub fn frame(&self, t: f64) -> Result<Node> {
        self.context.with(|ctx| {
            let frame = self.frame.clone().restore(&ctx)?;
            let component = self.component.clone().restore(&ctx)?;
            let video = self.video.clone().restore(&ctx)?;
            let json: String = budgeted(&self.deadline, || {
                frame.call((component, t, video)).catch(&ctx)
            })
            .map_err(|(e, overran)| self.modules.failure(e, overran, &format!("frame(t={t})")))?;
            serde_json::from_str(&json)
                .with_context(|| format!("rendering t={t}s: invalid node tree"))
        })
    }
}

/// Resolves and loads one scene's modules: project files under `root`, and the `gve` library.
#[derive(Clone)]
struct Modules(Rc<ModuleSet>);

struct ModuleSet {
    root: PathBuf,
    /// `root` with symlinks resolved: every imported file must be inside it.
    real_root: PathBuf,
    loaded: RefCell<HashMap<String, Transpiled>>,
    /// The first resolve/load failure, reported as is (QuickJS only sees a generic error).
    error: RefCell<Option<String>>,
}

const EXTENSIONS: [&str; 4] = ["tsx", "ts", "jsx", "js"];
/// Imported as a default-exported string (subtitles, data, copy).
const TEXT_EXTENSIONS: [&str; 5] = ["srt", "vtt", "txt", "csv", "md"];

impl Modules {
    fn resolve_name(&self, base: &str, name: &str) -> Result<String, String> {
        let library = |file: String| {
            let module = format!("gve:{file}");
            LIBRARY
                .contains_key(&module)
                .then_some(module)
                .ok_or_else(|| format!("there's no module \"{name}\""))
        };
        if name == "gve" {
            return library("index.ts".into());
        }
        if let Some(sub) = name.strip_prefix("gve/") {
            return library(format!("{sub}.ts"));
        }
        if base.starts_with("gve:") {
            return library(name.trim_start_matches("./").into());
        }
        if !name.starts_with("./") && !name.starts_with("../") {
            return Err(if name.starts_with('/') {
                format!(
                    "{base}: can't import \"{name}\": use a path relative to the importing file"
                )
            } else {
                format!(
                    "{base}: can't import \"{name}\": only \"gve\" and relative paths can be imported"
                )
            });
        }
        let root = &self.0.root;
        let dir = Path::new(base)
            .strip_prefix(root)
            .ok()
            .and_then(Path::parent)
            .unwrap_or(Path::new(""));
        let file = normalize(&dir.join(name))
            .map(|relative| root.join(relative))
            .ok_or_else(|| {
                format!("{base}: can't import \"{name}\": it's outside the project folder")
            })?;
        let with_extension = |ext: &str| {
            let mut path = file.clone().into_os_string();
            path.push(format!(".{ext}"));
            PathBuf::from(path)
        };
        let found = std::iter::once(file.clone())
            .chain(EXTENSIONS.map(with_extension))
            .chain(EXTENSIONS.map(|ext| file.join(format!("index.{ext}"))))
            .find(|candidate| candidate.is_file())
            .ok_or_else(|| format!("{base}: can't find \"{name}\""))?;
        if !fs::canonicalize(&found).is_ok_and(|real| real.starts_with(&self.0.real_root)) {
            return Err(format!(
                "{base}: can't import \"{name}\": it's outside the project folder"
            ));
        }
        Ok(found.to_string_lossy().into_owned())
    }

    fn load_code(&self, name: &str) -> Result<String, String> {
        if let Some(module) = LIBRARY.get(name) {
            return Ok(module.code.clone());
        }
        // Extensions match case-insensitively (`NOTES.TXT`, `Title.TSX`).
        let ext = Path::new(name)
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
        let source = fs::read_to_string(name).map_err(|e| format!("{name}: {e}"))?;
        if ext == "json" {
            serde_json::from_str::<serde::de::IgnoredAny>(&source)
                .map_err(|e| format!("{name}: {e}"))?;
            return Ok(format!("export default {source};"));
        }
        if TEXT_EXTENSIONS.contains(&ext) {
            let text = serde_json::to_string(&source).map_err(|e| format!("{name}: {e}"))?;
            return Ok(format!("export default {text};"));
        }
        let module = transpile(name, &source)?;
        let code = module.code.clone();
        self.0.loaded.borrow_mut().insert(name.into(), module);
        Ok(code)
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
        match LIBRARY.get(name) {
            Some(module) => Some(f(module)),
            None => self.0.loaded.borrow().get(name).map(f),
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
        let mut message = format!("{name}: {}", exception.message().unwrap_or_default());
        let mut frame = None;
        for line in exception.stack().unwrap_or_default().lines() {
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
        self.remember(self.resolve_name(base, name))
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
        let code = self
            .remember(self.load_code(name))
            .map_err(|message| rquickjs::Error::new_loading_message(name, message))?;
        Module::declare(ctx.clone(), name, code)
    }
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
    f: impl FnOnce() -> Result<T, E>,
) -> Result<T, (E, bool)> {
    let end = Instant::now() + BUDGET;
    deadline.set(Some(end));
    let result = f();
    deadline.set(None);
    result.map_err(|e| (e, Instant::now() >= end))
}
