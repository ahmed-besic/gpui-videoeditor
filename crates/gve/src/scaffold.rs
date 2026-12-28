//! `gve new` and `gve types`: a project folder from an embedded template, with the agent guide
//! and the types editors check scenes against.

use std::{fs, path::Path};

use anyhow::{Context as _, Result, bail, ensure};

use crate::js;

macro_rules! files {
    ($dir:literal: $($file:literal),+) => {
        &[$(($file, include_str!(concat!("../../../templates/", $dir, "/", $file)))),+]
    };
}

type Files = &'static [(&'static str, &'static str)];

pub const TEMPLATES: &[(&str, Files)] = &[
    ("blank", files!("blank": "scene.tsx", "README.md")),
    (
        "explainer",
        files!("explainer": "scene.tsx", "README.md", "words.json"),
    ),
    (
        "vertical-short",
        files!("vertical-short": "scene.tsx", "README.md"),
    ),
    (
        "product-launch",
        files!("product-launch": "scene.tsx", "README.md"),
    ),
    (
        "data-story",
        files!("data-story": "scene.tsx", "README.md", "data.csv"),
    ),
    ("math", files!("math": "scene.tsx", "README.md")),
];

const AGENTS: &str = include_str!("../../../docs/AGENTS.md");
const REFERENCE: &str = include_str!("../../../docs/REFERENCE.md");

/// Type-checks scenes against `gve.d.ts`, whose ambient modules declare `gve`,
/// `gve/jsx-runtime`, `gve/kit` and `gve/math`.
const TSCONFIG: &str = r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "Bundler",
    "jsx": "react-jsx",
    "jsxImportSource": "gve",
    "strict": true,
    "noEmit": true,
    "allowImportingTsExtensions": true,
    "resolveJsonModule": true,
    "types": []
  },
  "include": ["**/*.tsx", "**/*.ts", "gve.d.ts"]
}
"#;

/// Creates `dir` (new or empty) from `template`; returns the files written.
pub fn new(dir: &Path, template: &str) -> Result<Vec<String>> {
    // An unset shell variable, usually. `exists` is false for "", but writes land in the current folder.
    ensure!(
        !dir.as_os_str().is_empty(),
        "the folder name is empty: name a folder, or leave it out to use the current one"
    );
    let Some((_, files)) = TEMPLATES.iter().find(|(name, _)| *name == template) else {
        let names: Vec<_> = TEMPLATES.iter().map(|(name, _)| *name).collect();
        bail!(
            "unknown template '{template}': expected one of {}",
            names.join(", ")
        );
    };
    if dir.exists() {
        let empty = fs::read_dir(dir)
            .with_context(|| format!("reading {}", dir.display()))?
            .next()
            .is_none();
        ensure!(empty, "{} already exists and isn't empty", dir.display());
    }
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let declarations = js::declarations();
    let extra = [
        ("AGENTS.md", AGENTS),
        ("REFERENCE.md", REFERENCE),
        ("gve.d.ts", declarations.as_str()),
        ("tsconfig.json", TSCONFIG),
    ];
    let mut written = Vec::new();
    for (name, contents) in files.iter().copied().chain(extra) {
        let path = dir.join(name);
        fs::write(&path, contents).with_context(|| format!("writing {}", path.display()))?;
        written.push(path.display().to_string());
    }
    Ok(written)
}
