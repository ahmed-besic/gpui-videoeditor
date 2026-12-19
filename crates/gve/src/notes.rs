//! Notes pinned on a video in Studio: `<scene stem>.notes.json` next to the scene. `check` lists
//! the open ones; the agent answers each with `status: "done"` and a `reply`.
//!
//! Fields this version doesn't know are kept, so a load → save round trip never drops them.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Default, Deserialize, Serialize)]
pub struct Notes {
    pub notes: Vec<Note>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Deserialize, Serialize)]
pub struct Note {
    pub id: String,
    /// Seconds.
    pub t: f64,
    /// Video px.
    pub x: f64,
    pub y: f64,
    /// The element path `inspect` and `check` print; none for a pin on empty space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element: Option<String>,
    /// The element's text, to find it again after edits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub note: String,
    #[serde(default)]
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Open,
    Done,
}

/// `scene.tsx` → `scene.notes.json`. A scene named without its extension (`a.b` for
/// `a.b.tsx`) keeps its whole name: `a.b.notes.json`.
pub fn path(scene: &Path) -> PathBuf {
    let script = ["tsx", "ts", "jsx", "js", "mjs", "cjs"];
    match scene.extension().and_then(|e| e.to_str()) {
        Some(ext) if script.contains(&ext) => scene.with_extension("notes.json"),
        _ => {
            let mut name = scene.as_os_str().to_owned();
            name.push(".notes.json");
            name.into()
        }
    }
}

/// The scene's notes; none when there's no notes file.
pub fn load(scene: &Path) -> Result<Notes> {
    let path = path(scene);
    let json = match std::fs::read_to_string(&path) {
        Ok(json) => json,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Notes::default()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    serde_json::from_str(&json).with_context(|| format!("{} is malformed", path.display()))
}

/// Writes the notes file atomically, so Studio and an agent never see half of it.
#[cfg_attr(not(test), expect(dead_code, reason = "Studio writes notes (#44)"))]
pub fn save(scene: &Path, notes: &Notes) -> Result<()> {
    let path = path(scene);
    // Per process, so two Studio windows on one scene never write the same temp file.
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let json = serde_json::to_string_pretty(notes)? + "\n";
    std::fs::write(&tmp, json).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, &path).with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_file_sits_next_to_the_scene_however_it_is_named() {
        for (scene, notes) in [
            ("scene.tsx", "scene.notes.json"),
            ("dir/intro.js", "dir/intro.notes.json"),
            ("a.b", "a.b.notes.json"),
            ("scene", "scene.notes.json"),
        ] {
            assert_eq!(path(Path::new(scene)), Path::new(notes), "{scene}");
        }
    }

    #[test]
    fn round_trip_keeps_unknown_fields() {
        let dir = std::env::temp_dir().join(format!("gve-notes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let scene = dir.join("scene.tsx");
        let json = r#"{ "version": 2, "notes": [
            { "id": "n1", "t": 1.5, "x": 10, "y": 20, "note": "too late",
              "until": 3, "box": { "w": 40, "h": 30 } }
        ] }"#;
        std::fs::write(path(&scene), json).unwrap();

        let mut notes = load(&scene).unwrap();
        notes.notes[0].status = Status::Done;
        save(&scene, &notes).unwrap();

        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(path(&scene)).unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(saved["version"], 2);
        let note = &saved["notes"][0];
        assert_eq!(note["until"], 3);
        assert_eq!(note["box"]["w"], 40);
        assert_eq!(note["status"], "done");
        assert_eq!(note["note"], "too late");
    }
}
