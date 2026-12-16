//! Bare imports (`"d3-scale"`, `"@scope/pkg/sub"`) from the project's `node_modules`, resolved
//! like a bundler: `package.json` `exports`, else `module` (for imports), else `main`.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::SystemTime,
};

use serde_json::{Map, Value};

/// What asks for a package: an ES `import` or a CommonJS `require()`.
#[derive(Clone, Copy)]
pub enum Kind {
    Import,
    Require,
}

impl Kind {
    /// `exports`/`imports` conditions, matched in the order the package lists them. `node` and
    /// `require` only count when nothing else matches: GVE isn't Node.
    fn conditions(self, fallback: bool) -> &'static [&'static str] {
        match (self, fallback) {
            (Kind::Import, false) => &["import", "module", "default"],
            (Kind::Require, false) => &["require", "default"],
            (_, true) => &["import", "module", "require", "node", "default"],
        }
    }
}

/// Splits a bare specifier into the package name and its subpath (`"."` or `"./sub"`).
pub fn split(specifier: &str) -> Option<(&str, String)> {
    let end = match specifier.strip_prefix('@') {
        Some(scoped) => 1 + scoped.find('/')? + 1,
        None => 0,
    };
    let end = specifier[end..]
        .find('/')
        .map_or(specifier.len(), |i| end + i);
    let (name, rest) = specifier.split_at(end);
    (!name.is_empty() && !name.ends_with('/')).then(|| (name, format!(".{rest}")))
}

/// The package a module path belongs to: what follows its last `node_modules/`.
pub fn owner(path: &str) -> Option<&str> {
    let (_, rest) = path.rsplit_once("node_modules/")?;
    split(rest).map(|(name, _)| name)
}

/// The file `subpath` of the package in `dir` points at, before extension probing.
pub fn entry(dir: &Path, subpath: &str, kind: Kind) -> Result<PathBuf, String> {
    let manifest = manifest(&dir.join("package.json"))?;
    let Some(exports) = manifest.get("exports") else {
        return Ok(dir.join(match subpath {
            "." => main(&manifest).unwrap_or("index"),
            sub => sub,
        }));
    };
    let subpaths = exports
        .as_object()
        .filter(|map| map.keys().any(|key| key.starts_with('.')));
    let target = match subpaths {
        Some(subpaths) => lookup(subpaths, subpath, kind),
        None => (subpath == ".")
            .then(|| matching(exports, kind).map(str::to_string))
            .flatten(),
    }
    .ok_or_else(|| format!("its package.json doesn't export \"{subpath}\""))?;
    inside(dir, &target).ok_or_else(|| {
        format!("its package.json exports \"{subpath}\" as \"{target}\", outside the package")
    })
}

/// What `#name` maps to in the `imports` of the package.json in `dir`: `./file` in the package,
/// or another package.
pub fn import(dir: &Path, specifier: &str, kind: Kind) -> Result<String, String> {
    let path = dir.join("package.json");
    manifest(&path)?
        .get("imports")
        .and_then(Value::as_object)
        .and_then(|imports| lookup(imports, specifier, kind))
        .ok_or_else(|| format!("{} has no \"imports\" entry for it", path.display()))
}

/// `dir/target` for a `./…` target that stays inside `dir`.
pub fn inside(dir: &Path, target: &str) -> Option<PathBuf> {
    let target = super::normalize(Path::new(target.strip_prefix("./")?))?;
    Some(dir.join(target))
}

/// The entry named by the package.json in folder `dir` (`require("./lib")`), if any.
pub fn folder_main(dir: &Path) -> Option<PathBuf> {
    let manifest = manifest(&dir.join("package.json")).ok()?;
    main(&manifest).map(|main| dir.join(main))
}

/// `module`, else `main`, for imports and `require()` alike: a dual package (no `exports`)
/// then loads once, so both see one instance.
fn main(manifest: &Value) -> Option<&str> {
    let field = |name: &str| manifest.get(name).and_then(Value::as_str);
    field("module").or_else(|| field("main"))
}

/// Whether the nearest package.json above `file`, inside its package, says `"type": "module"`.
pub fn is_module_scope(file: &Path) -> bool {
    file.ancestors()
        .skip(1)
        .take_while(|dir| !dir.ends_with("node_modules"))
        .map(|dir| dir.join("package.json"))
        .find(|path| path.is_file())
        .and_then(|path| manifest(&path).ok())
        .is_some_and(|manifest| manifest.get("type").and_then(Value::as_str) == Some("module"))
}

/// Resolves `key` in an `exports` or `imports` map: exact keys, then `*` patterns (the longest
/// prefix wins), then conditions.
fn lookup(map: &Map<String, Value>, key: &str, kind: Kind) -> Option<String> {
    if let Some(value) = map.get(key) {
        return matching(value, kind).map(str::to_string);
    }
    let (value, star) = map
        .iter()
        .filter_map(|(pattern, value)| {
            let (prefix, suffix) = pattern.split_once('*')?;
            let star = key.strip_prefix(prefix)?.strip_suffix(suffix)?;
            Some((prefix.len(), value, star))
        })
        .max_by_key(|(prefix, ..)| *prefix)
        .map(|(_, value, star)| (value, star))?;
    matching(value, kind).map(|target| target.replace('*', star))
}

/// The target for `kind`'s conditions; `node` and `require` count only if nothing else matches.
fn matching(value: &Value, kind: Kind) -> Option<&str> {
    [false, true]
        .into_iter()
        .find_map(|fallback| target(value, kind.conditions(fallback)))
}

/// The first target whose conditions match, in the package's order. `null` means "not exported".
fn target<'a>(value: &'a Value, conditions: &[&str]) -> Option<&'a str> {
    match value {
        Value::String(target) => Some(target.as_str()),
        Value::Array(targets) => targets.iter().find_map(|t| target(t, conditions)),
        Value::Object(map) => map
            .iter()
            .filter(|(condition, _)| conditions.contains(&condition.as_str()))
            .find_map(|(_, value)| target(value, conditions)),
        _ => None,
    }
}

/// Node's built-in modules: importing them is an error unless a same-named package is installed
/// (`events`, `buffer`, … polyfills are DOM-free).
pub fn is_builtin(name: &str) -> bool {
    const BUILTINS: &[&str] = &[
        "assert",
        "async_hooks",
        "buffer",
        "child_process",
        "cluster",
        "console",
        "constants",
        "crypto",
        "dgram",
        "diagnostics_channel",
        "dns",
        "domain",
        "events",
        "fs",
        "http",
        "http2",
        "https",
        "inspector",
        "module",
        "net",
        "os",
        "path",
        "perf_hooks",
        "process",
        "punycode",
        "querystring",
        "readline",
        "repl",
        "stream",
        "string_decoder",
        "sys",
        "timers",
        "tls",
        "trace_events",
        "tty",
        "url",
        "util",
        "v8",
        "vm",
        "wasi",
        "worker_threads",
        "zlib",
    ];
    BUILTINS.contains(&name)
}

/// A file's contents prepared once per process, until the file changes.
pub struct Cache<T>(LazyLock<Mutex<HashMap<PathBuf, (Stamp, Arc<T>)>>>);

type Stamp = (Option<SystemTime>, u64);

impl<T> Cache<T> {
    pub const fn new() -> Self {
        Self(LazyLock::new(Mutex::default))
    }

    /// `path`'s prepared contents; `prepare` runs on a miss. Failures aren't cached.
    pub fn get(
        &self,
        path: &Path,
        prepare: impl FnOnce(String) -> Result<T, String>,
    ) -> Result<Arc<T>, String> {
        let error = |e: std::io::Error| format!("{}: {e}", path.display());
        let metadata = fs::metadata(path).map_err(error)?;
        let stamp = (metadata.modified().ok(), metadata.len());
        let mut cache = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cached, value)) = cache.get(path)
            && *cached == stamp
        {
            return Ok(value.clone());
        }
        let value = Arc::new(prepare(fs::read_to_string(path).map_err(error)?)?);
        cache.insert(path.to_path_buf(), (stamp, value.clone()));
        Ok(value)
    }
}

static MANIFESTS: Cache<Value> = Cache::new();

/// A parsed `package.json`; a package without one is `{}`.
fn manifest(path: &Path) -> Result<Arc<Value>, String> {
    if !path.is_file() {
        return Ok(Arc::new(Value::Object(Default::default())));
    }
    MANIFESTS.get(path, |text| {
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    })
}
