//! TS/TSX/JSX/JS → ESM with oxc, with source maps; the embedded `gve` library; `gve.d.ts`.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use oxc::{
    allocator::Allocator,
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
];

/// Module names of library files are `gve:<file>`; transpiled once per process.
pub static LIBRARY: LazyLock<HashMap<String, Transpiled>> = LazyLock::new(|| {
    LIBRARY_SOURCES
        .iter()
        .map(|(file, source)| {
            let name = format!("gve:{file}");
            let module =
                transpile(&name, source).unwrap_or_else(|e| panic!("embedded gve library: {e}"));
            (name, module)
        })
        .collect()
});

pub struct Transpiled {
    pub code: String,
    /// The original source, for code frames.
    pub source: String,
    /// `(generated line, generated column, original line, original column)`, 0-based, sorted.
    mappings: Vec<(u32, u32, u32, u32)>,
}

impl Transpiled {
    /// Maps a 1-based generated position back to the 1-based original position.
    pub fn original(&self, line: u32, column: u32) -> Option<(u32, u32)> {
        let at = (line.checked_sub(1)?, column.saturating_sub(1));
        let index = self.mappings.partition_point(|&(l, c, _, _)| (l, c) <= at);
        let &(_, _, line, column) = self.mappings.get(index.checked_sub(1)?)?;
        Some((line + 1, column + 1))
    }
}

/// Strips types and compiles JSX (automatic runtime from `gve/jsx-runtime`). Syntax errors
/// come back as `name:line:col: message` with a code frame.
pub fn transpile(name: &str, source: &str) -> Result<Transpiled, String> {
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

/// `gve.d.ts`: the library's public types for agents' editors and type checks, generated
/// from the library sources with isolated declarations, one ambient module per file.
#[allow(dead_code, reason = "the CLI wires up gve.d.ts in a later milestone")]
pub fn declarations() -> String {
    let mut out = String::from("// Generated by gve from its embedded library. Do not edit.\n");
    for (file, source) in LIBRARY_SOURCES
        .iter()
        .filter(|(file, _)| *file != "host.ts")
    {
        let allocator = Allocator::default();
        let program = Parser::new(&allocator, source, SourceType::ts())
            .parse()
            .program;
        let dts = IsolatedDeclarations::new(
            &allocator,
            IsolatedDeclarationsOptions {
                strip_internal: true,
            },
        )
        .build(&program)
        .program;
        let mut code = Codegen::new()
            .with_options(CodegenOptions {
                comments: CommentOptions {
                    jsdoc: true,
                    ..CommentOptions::disabled()
                },
                ..CodegenOptions::default()
            })
            .build(&dts)
            .code;
        for (other, _) in LIBRARY_SOURCES {
            let stem = other.trim_end_matches(".ts");
            code = code.replace(&format!("\"./{other}\""), &format!("\"gve/{stem}\""));
        }
        let module = match file.trim_end_matches(".ts") {
            "index" => "gve".to_string(),
            stem => format!("gve/{stem}"),
        };
        out.push_str(&format!("\ndeclare module \"{module}\" {{\n"));
        for line in code.lines() {
            // `declare` is implied inside an ambient module (and an error there).
            match line.strip_prefix("export declare ") {
                Some(rest) => out.push_str(&format!("  export {rest}\n")),
                None => out.push_str(&format!(
                    "  {}\n",
                    line.strip_prefix("declare ").unwrap_or(line)
                )),
            }
        }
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
