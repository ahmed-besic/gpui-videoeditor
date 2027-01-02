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

#[derive(Default)]
pub struct Watched {
    /// With their stamps. A folder's stamp changes when an entry is added or removed.
    files: HashMap<PathBuf, Option<Stamp>>,
    until_loaded: Vec<PathBuf>,
}

impl Watched {
    /// Call before reading `path`: a write during the read then counts as a change. A missing
    /// file changes when it's created.
    pub fn add(&mut self, path: &Path) {
        if !self.files.contains_key(path) {
            self.files.insert(path.to_path_buf(), stamp(path));
        }
    }

    /// `add`, but `loaded` forgets it.
    pub fn add_until_loaded(&mut self, path: &Path) {
        if !self.files.contains_key(path) {
            self.add(path);
            self.until_loaded.push(path.to_path_buf());
        }
    }

    pub fn loaded(&mut self) {
        for path in self.until_loaded.drain(..) {
            self.files.remove(&path);
        }
    }

    /// Whether any file isn't what it was when it was added.
    pub fn changed(&self) -> bool {
        self.files.iter().any(|(path, seen)| stamp(path) != *seen)
    }
}
