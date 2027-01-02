//! The project files a scene uses, noted by what reads them (the module loader and the assets),
//! so Studio reloads when one of those changes and for no other file.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// A file's modification time and size.
pub type Stamp = (Option<SystemTime>, u64);

/// `path`'s stamp, or None if it's missing.
pub fn stamp(path: &Path) -> Option<Stamp> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok(), meta.len()))
}

/// The files with their stamps. A folder's stamp changes when an entry is added or removed.
#[derive(Default)]
pub struct Watched(HashMap<PathBuf, Option<Stamp>>);

impl Watched {
    /// Call before reading `path`: a write during the read then counts as a change. A missing
    /// file changes when it's created.
    pub fn add(&mut self, path: &Path) {
        if !self.0.contains_key(path) {
            self.0.insert(path.to_path_buf(), stamp(path));
        }
    }

    /// Whether any file isn't what it was when it was added.
    pub fn changed(&self) -> bool {
        self.0.iter().any(|(path, seen)| stamp(path) != *seen)
    }
}
