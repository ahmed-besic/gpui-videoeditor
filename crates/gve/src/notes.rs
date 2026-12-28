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

impl Note {
    /// A section note's end, in seconds (`until`). Read from the fields kept as they are, so a
    /// save writes them back unchanged.
    pub fn until(&self) -> Option<f64> {
        self.extra.get("until")?.as_f64()
    }

    pub fn tag(&self) -> Option<&str> {
        self.extra.get("tag")?.as_str()
    }
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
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

/// Appends the note `make` builds from a fresh id: `n` and one more than the highest `n` number in
/// the file, so no id still in it comes back. Returns the notes as saved and the id.
pub fn add(scene: &Path, make: impl FnOnce(String) -> Note) -> Result<(Notes, String)> {
    let mut id = String::new();
    let notes = edit(scene, |notes| {
        let last = notes
            .iter()
            .filter_map(|n| n.id.strip_prefix('n')?.parse::<u64>().ok())
            .max()
            .unwrap_or(0);
        id = format!("n{}", last + 1);
        notes.push(make(id.clone()));
    })?;
    Ok((notes, id))
}

/// Accepts an answered note: it leaves the file. Returns the notes as saved.
pub fn accept(scene: &Path, id: &str) -> Result<Notes> {
    edit(scene, |notes| notes.retain(|n| n.id != id))
}

/// Reopens an answered note; its reply stays as history. Returns the notes as saved.
pub fn reopen(scene: &Path, id: &str) -> Result<Notes> {
    edit(scene, |notes| {
        for note in notes.iter_mut().filter(|n| n.id == id) {
            note.status = Status::Open;
        }
    })
}

/// Changes the file as it is now, so an edit the agent just made isn't overwritten.
fn edit(scene: &Path, change: impl FnOnce(&mut Vec<Note>)) -> Result<Notes> {
    let mut notes = load(scene)?;
    change(&mut notes.notes);
    save(scene, &notes)?;
    Ok(notes)
}

/// Writes the notes file atomically, so Studio and an agent never see half of it.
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
        let dir = std::env::temp_dir().join(format!("gve-notes-round-{}", std::process::id()));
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

    /// A scene in its own temp folder whose notes file holds one open and one answered note,
    /// with fields this version doesn't know.
    fn answered(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gve-notes-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let scene = dir.join("scene.tsx");
        let json = r#"{ "version": 2, "notes": [
            { "id": "n1", "t": 1, "x": 0, "y": 0, "note": "louder" },
            { "id": "n2", "t": 2, "x": 0, "y": 0, "note": "too late", "status": "done",
              "reply": "starts at 0.4s", "box": { "w": 40 } }
        ] }"#;
        std::fs::write(path(&scene), json).unwrap();
        scene
    }

    fn saved(scene: &Path) -> Value {
        let json = std::fs::read_to_string(path(scene)).unwrap();
        std::fs::remove_dir_all(scene.parent().unwrap()).unwrap();
        serde_json::from_str(&json).unwrap()
    }

    fn note(id: String) -> Note {
        Note {
            id,
            t: 2.5,
            x: 120.,
            y: 40.,
            element: Some("#title".into()),
            text: Some("Hello".into()),
            note: "bigger".into(),
            status: Status::Open,
            reply: None,
            extra: Map::new(),
        }
    }

    #[test]
    fn add_appends_a_note_and_keeps_the_others_and_unknown_fields() {
        let scene = answered("add");
        let (_, id) = add(&scene, note).unwrap();
        let saved = saved(&scene);
        assert_eq!(id, "n3");
        assert_eq!(saved["version"], 2);
        assert_eq!(saved["notes"][1]["box"]["w"], 40);
        assert_eq!(
            saved["notes"][2],
            serde_json::json!({ "id": "n3", "t": 2.5, "x": 120.0, "y": 40.0, "element": "#title",
                                "text": "Hello", "note": "bigger", "status": "open" })
        );
    }

    #[test]
    fn add_never_reuses_an_id_in_the_file() {
        for (ids, fresh) in [
            // No notes file yet: add makes it.
            (&[][..], "n1"),
            (&["n1", "n2", "n3"][..], "n4"),
            // A gap left by an accepted note, and ids the agent or a newer version wrote.
            (&["n1", "n3", "intro", "n9x"][..], "n4"),
        ] {
            let dir = std::env::temp_dir().join(format!(
                "gve-notes-ids-{}-{}",
                ids.len(),
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let scene = dir.join("scene.tsx");
            let notes = ids
                .iter()
                .map(|id| serde_json::json!({ "id": id, "t": 0, "x": 0, "y": 0, "note": "" }));
            let json = serde_json::json!({ "notes": notes.collect::<Vec<_>>() });
            if !ids.is_empty() {
                std::fs::write(path(&scene), json.to_string()).unwrap();
            }

            let (_, id) = add(&scene, note).unwrap();
            saved(&scene);
            assert_eq!(id, fresh, "{ids:?}");
        }
    }

    #[test]
    fn a_section_note_saves_its_range_and_loads_back_unchanged() {
        let scene = answered("section");
        let until = Map::from_iter([("until".to_owned(), Value::from(5.0))]);
        let (_, id) = add(&scene, |id| Note {
            t: 3.0,
            extra: until,
            ..note(id)
        })
        .unwrap();
        let written = std::fs::read_to_string(path(&scene)).unwrap();

        let loaded = load(&scene).unwrap();
        save(&scene, &loaded).unwrap();

        let section = loaded.notes.iter().find(|n| n.id == id).unwrap();
        assert_eq!((section.t, section.until()), (3.0, Some(5.0)));
        assert_eq!(std::fs::read_to_string(path(&scene)).unwrap(), written);
        assert_eq!(saved(&scene)["notes"][2]["until"], 5.0);
    }

    #[test]
    fn accept_removes_only_that_note() {
        let scene = answered("accept");
        accept(&scene, "n2").unwrap();
        let saved = saved(&scene);
        assert_eq!(saved["version"], 2);
        assert_eq!(saved["notes"].as_array().unwrap().len(), 1);
        assert_eq!(saved["notes"][0]["id"], "n1");
    }

    #[test]
    fn reopen_keeps_the_reply_and_unknown_fields() {
        let scene = answered("reopen");
        reopen(&scene, "n2").unwrap();
        let saved = saved(&scene);
        let note = &saved["notes"][1];
        assert_eq!(note["status"], "open");
        assert_eq!(note["reply"], "starts at 0.4s");
        assert_eq!(note["box"]["w"], 40);
        assert_eq!(saved["version"], 2);
    }
}
