//! TS/TSX/JSX/JS → ESM with oxc, with source maps; the embedded `gve` library; `gve.d.ts`.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use oxc::{
    allocator::Allocator,
    ast::ast::{Argument, AssignmentExpression, CallExpression, Expression, ObjectPropertyKind},
    ast_visit::{Visit, walk},
    codegen::{Codegen, CodegenOptions, CommentOptions},
    diagnostics::OxcDiagnostic,
    isolated_declarations::{IsolatedDeclarations, IsolatedDeclarationsOptions},
    parser::Parser,
    semantic::SemanticBuilder,
    span::SourceType,
    transformer::{JsxOptions, JsxRuntime, TransformOptions, Transformer},
};

/// The `gve` library sources (repo `js/`), embedded at compile time.
const LIBRARY_SOURCES: &[(&str, &str)] = &[
    ("index.ts", include_str!("../../../../js/index.ts")),
    (
        "jsx-runtime.ts",
        include_str!("../../../../js/jsx-runtime.ts"),
    ),
    ("time.ts", include_str!("../../../../js/time.ts")),
    ("animation.ts", include_str!("../../../../js/animation.ts")),
    ("host.ts", include_str!("../../../../js/host.ts")),
    (
        "transitions.ts",
        include_str!("../../../../js/transitions.ts"),
    ),
    ("captions.ts", include_str!("../../../../js/captions.ts")),
    ("text.ts", include_str!("../../../../js/text.ts")),
    // `gve/kit`. Library modules share one flat namespace, so kit files keep distinct names.
    ("kit.ts", include_str!("../../../../js/kit/index.ts")),
    ("titles.tsx", include_str!("../../../../js/kit/titles.tsx")),
    ("charts.tsx", include_str!("../../../../js/kit/charts.tsx")),
    ("code.tsx", include_str!("../../../../js/kit/code.tsx")),
    (
        "backgrounds.tsx",
        include_str!("../../../../js/kit/backgrounds.tsx"),
    ),
    ("shared.ts", include_str!("../../../../js/kit/shared.ts")),
    ("numbers.ts", include_str!("../../../../js/kit/numbers.ts")),
    (
        "tokenize.ts",
        include_str!("../../../../js/kit/tokenize.ts"),
    ),
    // `gve/math`.
    ("math.ts", include_str!("../../../../js/math/index.ts")),
    ("tex.ts", include_str!("../../../../js/math/tex.ts")),
    ("draw.tsx", include_str!("../../../../js/math/draw.tsx")),
    // Loaded from `MATHJAX`.
    ("mathjax.js", ""),
];

/// `js/math/mathjax.js` as QuickJS bytecode, from `build.rs`.
pub const MATHJAX: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mathjax.qjs"));

/// Module names of library files are `gve:<file>`; each file is transpiled lazily on first use.
static LIBRARY_CACHE: [OnceLock<Transpiled>; LIBRARY_SOURCES.len()] =
    [const { OnceLock::new() }; LIBRARY_SOURCES.len()];

fn library_index(name: &str) -> Option<usize> {
    let file = name.strip_prefix("gve:")?;
    LIBRARY_SOURCES.iter().position(|(f, _)| *f == file)
}

pub fn library_contains(name: &str) -> bool {
    library_index(name).is_some()
}

pub fn library_get(name: &str) -> Option<&'static Transpiled> {
    let idx = library_index(name)?;
    let (_, source) = LIBRARY_SOURCES[idx];
    Some(LIBRARY_CACHE[idx].get_or_init(|| {
        // A bundled package.
        if name.ends_with(".js") {
            return Transpiled::verbatim(source.to_string());
        }
        transpile(name, source, false).unwrap_or_else(|e| panic!("embedded gve library: {e}"))
    }))
}

pub struct Transpiled {
    pub code: String,
    /// The original source, for code frames.
    pub source: String,
    /// `(generated line, generated column, original line, original column)`, 0-based, sorted.
    mappings: Vec<(u32, u32, u32, u32)>,
}

impl Transpiled {
    /// A module that runs as written (a package's own JavaScript): nothing to map.
    pub fn verbatim(source: String) -> Self {
        Self {
            code: source.clone(),
            source,
            mappings: Vec::new(),
        }
    }

    /// Maps a 1-based generated position back to the 1-based original position.
    pub fn original(&self, line: u32, column: u32) -> Option<(u32, u32)> {
        let at = (line.checked_sub(1)?, column.saturating_sub(1));
        let index = self.mappings.partition_point(|&(l, c, _, _)| (l, c) <= at);
        let &(_, _, line, column) = self.mappings.get(index.checked_sub(1)?)?;
        Some((line + 1, column + 1))
    }
}

/// Strips types and compiles JSX (automatic runtime from `gve/jsx-runtime`). Syntax errors
/// come back as `name:line:col: message` with a code frame. With `sources`, elements know where
/// their JSX is (`jsxDEV`).
pub fn transpile(name: &str, source: &str, sources: bool) -> Result<Transpiled, String> {
    let allocator = Allocator::default();
    // oxc matches extensions case-sensitively; module files may be `Title.TSX`.
    let path = Path::new(name);
    let path = path.with_extension(path.extension().unwrap_or_default().to_ascii_lowercase());
    let source_type = SourceType::from_path(&path).map_err(|e| format!("{name}: {e}"))?;
    let parsed = Parser::new(&allocator, source, source_type).parse();
    first_error(name, source, &parsed.diagnostics)?;
    let mut program = parsed.program;
    let semantic = SemanticBuilder::new()
        .with_check_syntax_error(true)
        .build(&program);
    first_error(name, source, &semantic.diagnostics)?;
    let options = TransformOptions {
        jsx: JsxOptions {
            runtime: JsxRuntime::Automatic,
            import_source: Some("gve".into()),
            // A file with its own JSX runtime may have no `jsx-dev-runtime`.
            development: sources && !source.contains("@jsxImportSource"),
            ..JsxOptions::enable()
        },
        ..TransformOptions::default()
    };
    let transformed = Transformer::new(&allocator, Path::new(name), &options)
        .build_with_scoping(semantic.semantic.into_scoping(), &mut program);
    first_error(name, source, &transformed.diagnostics)?;
    let out = Codegen::new()
        .with_options(CodegenOptions {
            source_map_path: Some(PathBuf::from(name)),
            ..CodegenOptions::default()
        })
        .build(&program);
    let mappings = out.map.map_or_else(Vec::new, |map| {
        map.get_tokens()
            .map(|t| {
                (
                    t.get_dst_line(),
                    t.get_dst_col(),
                    t.get_src_line(),
                    t.get_src_col(),
                )
            })
            .collect()
    });
    Ok(Transpiled {
        code: out.code,
        source: source.into(),
        mappings,
    })
}

/// Whether a package's `.js` file is an ES module (it has `import`/`export`) or CommonJS.
pub fn is_module(source: &str) -> bool {
    let allocator = Allocator::default();
    Parser::new(&allocator, source, SourceType::unambiguous())
        .parse()
        .module_record
        .has_module_syntax
}

/// The module scenes `import { name }` from: `gve`, `gve/kit` or `gve/math` (`gve/jsx-runtime`
/// is for the compiler). Only values: transpiling drops the types.
pub fn library_module(name: &str) -> Option<&'static str> {
    let (_, module) = PUBLIC.into_iter().find(|(file, module)| {
        *module != "gve/jsx-runtime"
            && library_get(&format!("gve:{file}")).is_some_and(|library| {
                let allocator = Allocator::default();
                Parser::new(&allocator, &library.code, SourceType::mjs())
                    .parse()
                    .module_record
                    .exported_bindings
                    .contains_key(name)
            })
    })?;
    Some(module)
}

/// What a CommonJS module exports, found without running it, like Node's cjs-module-lexer:
/// `exports.a =`, `module.exports.a =`, `Object.defineProperty(exports, "a", …)`,
/// `module.exports = { a, b: … }`, and the modules it re-exports.
#[derive(Default)]
pub struct CommonJsExports {
    pub names: Vec<String>,
    /// `module.exports = require("…")`, `__exportStar(require("…"), exports)`.
    pub reexports: Vec<String>,
}

impl CommonJsExports {
    pub fn scan(source: &str) -> Self {
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, source, SourceType::cjs()).parse();
        let mut exports = Self::default();
        exports.visit_program(&parsed.program);
        exports
    }
}

impl<'a> Visit<'a> for CommonJsExports {
    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        if let Some(member) = it.left.as_member_expression() {
            if is_exports(member.object()) {
                self.names.extend(
                    member
                        .static_property_name()
                        .and_then(|name| name.as_str())
                        .map(str::to_string),
                );
            } else if member.is_specific_member_access("module", "exports") {
                match it.right.get_inner_expression() {
                    Expression::ObjectExpression(object) => {
                        self.names
                            .extend(object.properties.iter().filter_map(|property| {
                                let ObjectPropertyKind::ObjectProperty(property) = property else {
                                    return None;
                                };
                                let name = property.key.static_name()?;
                                name.as_js_str().as_str().map(str::to_string)
                            }));
                    }
                    Expression::CallExpression(call) => self.reexports.extend(required(call)),
                    _ => {}
                }
            }
        }
        walk::walk_assignment_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        let callee = match &it.callee {
            Expression::Identifier(id) => Some(id.name.as_str()),
            Expression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
            _ => None,
        };
        match (callee, it.arguments.as_slice()) {
            (Some("defineProperty"), [target, Argument::StringLiteral(name), ..])
                if it
                    .callee
                    .is_specific_member_access("Object", "defineProperty")
                    && target.as_expression().is_some_and(is_exports) =>
            {
                self.names.extend(name.value.as_str().map(str::to_string));
            }
            (Some("__exportStar" | "__export"), [Argument::CallExpression(call), ..]) => {
                self.reexports.extend(required(call));
            }
            _ => {}
        }
        walk::walk_call_expression(self, it);
    }
}

/// `exports` or `module.exports`.
fn is_exports(expression: &Expression) -> bool {
    expression.is_specific_id("exports")
        || expression.is_specific_member_access("module", "exports")
}

/// The specifier of `require("…")`.
fn required(call: &CallExpression) -> Option<String> {
    let Some(Argument::StringLiteral(specifier)) = call.arguments.first() else {
        return None;
    };
    call.callee
        .is_specific_id("require")
        .then(|| specifier.value.as_str().map(str::to_string))?
}

fn first_error<'a>(
    name: &str,
    source: &str,
    diagnostics: impl IntoIterator<Item = &'a OxcDiagnostic>,
) -> Result<(), String> {
    let Some(error) = diagnostics
        .into_iter()
        .find(|d| d.severity == oxc::diagnostics::Severity::Error)
    else {
        return Ok(());
    };
    let offset = error
        .labels
        .first()
        .map_or(0, |label| label.offset() as usize);
    let before = &source[..offset.min(source.len())];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .map_or(0, |l| l.encode_utf16().count())
        + 1;
    let mut message = format!(
        "{name}:{line}:{column}: {}\n{}",
        error.message,
        code_frame(source, line, column)
    );
    if let Some(help) = &error.help {
        message.push_str(&format!("\nhelp: {help}"));
    }
    Err(message)
}

/// The 1-based `line` (and the one before it) with a caret under `column`.
pub fn code_frame(source: &str, line: usize, column: usize) -> String {
    let width = line.to_string().len();
    let mut frame = String::new();
    for n in line.saturating_sub(1).max(1)..=line {
        let text = source.lines().nth(n - 1).unwrap_or_default();
        frame.push_str(&format!("{n:>width$} | {text}\n"));
    }
    // `column` counts UTF-16 units (as QuickJS and source maps do); pad one cell per char.
    let mut units = 0;
    let padding: String = source
        .lines()
        .nth(line - 1)
        .unwrap_or_default()
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units < column
        })
        .map(|c| if c == '\t' { '\t' } else { ' ' })
        .collect();
    frame.push_str(&format!("{:>width$} | {padding}^", ""));
    frame
}

/// The modules scenes import, and the only ones `gve.d.ts` declares: every other library file
/// is merged into the public module that reaches it, so internals aren't importable in types
/// either (and the runtime resolver only finds `gve` and `gve/…` names).
const PUBLIC: [(&str, &str); 4] = [
    ("index.ts", "gve"),
    ("jsx-runtime.ts", "gve/jsx-runtime"),
    ("kit.ts", "gve/kit"),
    ("math.ts", "gve/math"),
];

/// One library file's isolated declarations (`@internal` stripped).
fn declaration(file: &str, source: &str) -> String {
    let allocator = Allocator::default();
    let source_type = SourceType::from_path(file).unwrap_or_default();
    let program = Parser::new(&allocator, source, source_type).parse().program;
    let dts = IsolatedDeclarations::new(
        &allocator,
        IsolatedDeclarationsOptions {
            strip_internal: true,
        },
    )
    .build(&program)
    .program;
    Codegen::new()
        .with_options(CodegenOptions {
            comments: CommentOptions {
                jsdoc: true,
                ..CommentOptions::disabled()
            },
            ..CodegenOptions::default()
        })
        .build(&dts)
        .code
}

/// The library file a line imports or re-exports from (`from "./time.ts"`), if any.
fn relative_source(line: &str) -> Option<&'static str> {
    let (_, rest) = line.split_once("from \"./")?;
    let (file, _) = rest.split_once('"')?;
    LIBRARY_SOURCES
        .iter()
        .map(|(name, _)| *name)
        .find(|name| *name == file)
}

/// `gve.d.ts`: the library's public types for agents' editors and type checks, generated
/// from the library sources with isolated declarations, one ambient module per public module.
pub fn declarations() -> String {
    let public = |file: &str| PUBLIC.iter().find(|(f, _)| *f == file).map(|(_, m)| *m);
    let dts: HashMap<&str, String> = LIBRARY_SOURCES
        .iter()
        .filter(|(file, _)| !file.ends_with(".js"))
        .map(|(file, source)| (*file, declaration(file, source)))
        .collect();
    let mut out = String::from("// Generated by gve from its embedded library. Do not edit.\n");
    for (entry, module) in PUBLIC {
        // The entry, then every internal file its declarations reach.
        let mut files = vec![entry];
        let mut next = 0;
        while next < files.len() {
            for line in dts[files[next]].lines() {
                if let Some(file) = relative_source(line)
                    && public(file).is_none()
                    && !files.contains(&file)
                {
                    files.push(file);
                }
            }
            next += 1;
        }
        // Imports from other modules, merged per module so no name is imported twice.
        let mut imports: Vec<(String, Vec<String>)> = Vec::new();
        let mut body = String::new();
        for line in files.iter().flat_map(|file| dts[file].lines()) {
            match relative_source(line) {
                // Merged into this module.
                Some(file) if public(file).is_none() => continue,
                _ => {}
            }
            let line = PUBLIC
                .iter()
                .fold(line.to_string(), |line, (file, module)| {
                    line.replace(&format!("\"./{file}\""), &format!("\"{module}\""))
                });
            let named = line
                .strip_prefix("import ")
                .map(|rest| rest.strip_prefix("type ").unwrap_or(rest))
                .and_then(|rest| rest.strip_prefix('{')?.split_once("} from \""))
                .and_then(|(names, rest)| Some((names, rest.split_once('"')?.0)));
            if let Some((names, from)) = named {
                let index = match imports.iter().position(|(m, _)| m == from) {
                    Some(index) => index,
                    None => {
                        imports.push((from.to_string(), Vec::new()));
                        imports.len() - 1
                    }
                };
                for name in names.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                    if !imports[index].1.iter().any(|n| n == name) {
                        imports[index].1.push(name.to_string());
                    }
                }
                continue;
            }
            // `declare` is implied inside an ambient module (and an error there).
            let line = match line.strip_prefix("export declare ") {
                Some(rest) => format!("export {rest}"),
                None => line.strip_prefix("declare ").unwrap_or(&line).to_string(),
            };
            body.push_str(&format!("  {line}\n"));
        }
        out.push_str(&format!("\ndeclare module \"{module}\" {{\n"));
        for (from, names) in &imports {
            out.push_str(&format!(
                "  import type {{ {} }} from \"{from}\";\n",
                names.join(", ")
            ));
        }
        out.push_str(&body);
        out.push_str("}\n");
    }
    // Text files import as their contents (see the module loader).
    for ext in super::TEXT_EXTENSIONS {
        out.push_str(&format!(
            "\ndeclare module \"*.{ext}\" {{\n  const text: string;\n  export default text;\n}}\n"
        ));
    }
    out
}
