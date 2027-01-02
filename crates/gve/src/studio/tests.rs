use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc::Receiver},
    thread,
    time::{Duration, Instant},
};

use gpui::{BgraImage, Bounds, KeyContext, Keymap, Keystroke, point, px, size};

use super::{
    Next, Section, advance, bindings,
    canvas::fit,
    first_frame, frame_at, note_frame,
    ready::{self, Picture, Ready},
    timeline::{label_step, section_rows},
    transport::clock,
    worker::{self, Event, Frame, Mode, RenderThread, Target, Want},
};
use crate::{
    js::{Meta, Scene},
    notes,
    render::Renderer,
};

const SCENE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../templates/explainer/scene.tsx"
);

fn next_frame(events: &Receiver<Event>) -> Frame {
    loop {
        match events
            .recv_timeout(Duration::from_secs(60))
            .expect("render thread answered")
        {
            Event::Frame(frame) => return frame,
            Event::Loaded(_) | Event::Notes(_) => {}
            Event::Failed(e) => panic!("{e}"),
        }
    }
}

/// The next frame at full size, past a preview shown first.
fn next_sharp(events: &Receiver<Event>) -> Frame {
    std::iter::repeat_with(|| next_frame(events))
        .find(|f| f.sharp)
        .unwrap()
}

fn want(frame: u32, mode: Mode) -> Want {
    let scale = 0.5;
    Want { frame, scale, mode }
}

/// Waits until every frame of the video is ready.
fn wait_ready(ready: &Mutex<Ready>) {
    let start = Instant::now();
    while ready::lock(ready).next_missing(0).is_some() {
        assert!(start.elapsed() < Duration::from_secs(60), "frames get ready");
        thread::sleep(Duration::from_millis(5));
    }
}

/// Frame `i`'s picture once it's ready, or why it can't be drawn.
fn picture(ready: &Mutex<Ready>, i: u32) -> Result<Arc<Picture>, String> {
    let start = Instant::now();
    loop {
        if let Some((_, shown)) = ready::lock(ready).latest(i..=i) {
            return shown.map(|(picture, _)| picture);
        }
        assert!(start.elapsed() < Duration::from_secs(60), "frame {i} gets ready");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn should_show_the_exported_frame_when_paused_after_a_preview() {
    // Given Studio's render thread, which drew a smaller preview of the frame first
    let RenderThread {
        requests,
        events,
        thread,
        ..
    } = worker::spawn(Path::new(SCENE), 0.).unwrap();
    next_sharp(&events);
    requests.send(want(150, Mode::Scrub)).unwrap();
    let preview = next_frame(&events);
    assert_eq!(preview.image.size(0).width.0, 960);
    assert!(preview.targets.is_empty(), "boxes only on a sharp frame");

    // When it draws the paused frame at full size, measuring its boxes in the same draw
    requests.send(want(150, Mode::Still)).unwrap();
    let paused = next_frame(&events);
    assert!(!paused.targets.is_empty());

    // Then it's byte for byte what `gve frame --t 5` renders
    let scene = Scene::load(SCENE).unwrap();
    let mut renderer =
        Renderer::new(scene.meta, Path::new(SCENE).parent().unwrap(), false).unwrap();
    let exported = renderer.render_frame(scene.frame(5.0).unwrap()).unwrap();
    assert!(paused.image.as_bytes(0) == Some(exported.as_bytes()));

    // And closing the window (dropping the sender) stops the thread
    drop(requests);
    assert!(thread.join().is_ok());
}

#[test]
fn should_get_the_whole_video_ready_while_paused() {
    // Given Studio paused on a frame
    let scene = boxes_scene("ahead");
    let studio = worker::spawn(&scene, 0.).unwrap();
    next_sharp(&studio.events);

    // When nobody asks for anything
    wait_ready(&studio.ready);

    // Then another frame is there, pixel for pixel what drawing it gives
    let ready = picture(&studio.ready, 7).unwrap().unpack().unwrap();
    let loaded = Scene::load(&scene).unwrap();
    let mut renderer = Renderer::new(loaded.meta, scene.parent().unwrap(), false).unwrap();
    renderer.set_scale(0.5);
    let drawn = renderer.render_frame(loaded.frame(0.7).unwrap()).unwrap();
    assert!(ready.as_bytes(0) == Some(drawn.as_bytes()));

    drop(studio.requests);
    assert!(studio.thread.join().is_ok());
    let _ = std::fs::remove_dir_all(scene.parent().unwrap());
}

#[test]
fn should_redraw_only_the_frames_a_save_changes() {
    // Given a ready video whose box moves in its second half, and a sequence that
    // only marks the timeline
    let scene = boxes_scene("keep");
    let src = std::fs::read_to_string(&scene).unwrap();
    let moving = |x: u32, length: f64| {
        src.replace("export default function Video() {", "export default function Video({ t }) {")
            .replace("x: 300", &format!("x: t < 0.5 ? 300 : {x}"))
            .replace(
                "<div id=\"moved\"",
                &format!("<Sequence from={{0}} duration={{{length}}} /><div id=\"moved\""),
            )
            .replace("export const meta", "import { Sequence } from \"gve\"\nexport const meta")
    };
    std::fs::write(&scene, moving(200, 0.4)).unwrap();
    let studio = worker::spawn(&scene, 0.).unwrap();
    next_sharp(&studio.events);
    wait_ready(&studio.ready);
    let before = [2, 7].map(|i| picture(&studio.ready, i).unwrap());

    // When a save moves it elsewhere, and changes how long the sequence is
    std::fs::write(&scene, moving(100, 0.3)).unwrap();
    while !matches!(studio.events.recv().unwrap(), Event::Loaded(_)) {}
    wait_ready(&studio.ready);

    // Then the first half is the picture already drawn, and the second half a new one
    let after = [2, 7].map(|i| picture(&studio.ready, i).unwrap());
    assert!(Arc::ptr_eq(&before[0], &after[0]));
    assert!(before[1].unpack().unwrap().as_bytes(0) != after[1].unpack().unwrap().as_bytes(0));

    drop(studio.requests);
    assert!(studio.thread.join().is_ok());
    let _ = std::fs::remove_dir_all(scene.parent().unwrap());
}

#[test]
fn should_redraw_every_frame_when_an_image_changes() {
    // The image alone changes, or while a save has the scene broken for a moment.
    for broken in [false, true] {
        // Given a ready video that's one red image
        let scene = boxes_scene("image");
        let file = scene.with_file_name("fill.png");
        let fill = |rgb: [u8; 3]| image::RgbImage::from_pixel(8, 8, image::Rgb(rgb)).save(&file);
        fill([255, 0, 0]).unwrap();
        let src = r#"export const meta = { width: 400, height: 200, fps: 10, duration: 1 }
export default () => <img src="fill.png" class="size-full" />"#;
        std::fs::write(&scene, src).unwrap();
        let studio = worker::spawn(&scene, 0.).unwrap();
        next_sharp(&studio.events);
        wait_ready(&studio.ready);

        // When its file turns blue
        if broken {
            std::fs::write(&scene, "export default (").unwrap();
            while !matches!(studio.events.recv().unwrap(), Event::Failed(_)) {}
        }
        fill([0, 0, 255]).unwrap();
        if broken {
            while !matches!(studio.events.recv().unwrap(), Event::Failed(_)) {}
            std::fs::write(&scene, src).unwrap();
        }
        let paused = next_sharp(&studio.events);
        wait_ready(&studio.ready);

        // Then both the paused frame and the ones drawn ahead are blue (BGRA)
        let ahead = picture(&studio.ready, 7).unwrap().unpack().unwrap();
        let blue = [255, 0, 0, 255];
        assert_eq!(paused.image.as_bytes(0).unwrap()[..4], blue, "broken: {broken}");
        assert_eq!(ahead.as_bytes(0).unwrap()[..4], blue, "broken: {broken}");

        drop(studio.requests);
        assert!(studio.thread.join().is_ok());
        let _ = std::fs::remove_dir_all(scene.parent().unwrap());
    }
}

/// A picture that doesn't pack, another for each `seed`; all take the same memory.
fn noise(seed: u32) -> Picture {
    let mut x = seed + 1;
    let pixels = std::iter::repeat_with(|| {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (x >> 24) as u8
    });
    let pixels = pixels.take(64 * 64 * 4).collect();
    Picture::pack(&ready::image(BgraImage::from_bgra(64, 64, pixels).unwrap()))
}

#[test]
fn should_keep_the_frames_ahead_of_the_playhead_when_memory_is_full() {
    // Given room for three pictures
    let mut ready = Ready::new(noise(0).bytes() * 7 / 2);
    ready.restart(10, false);

    // When frames are drawn ahead of the playhead, and it moves on from 4 to 6
    let kept = [(4, 4), (5, 4), (6, 4), (7, 4), (7, 6), (8, 6)].map(|(frame, playhead)| {
        ready.add(frame, frame.into(), Vec::new(), Some(noise(frame)), playhead)
    });

    // Then a frame too far ahead isn't kept, and what the playhead has passed makes room for it
    assert_eq!(kept, [true, true, true, false, true, true]);
    assert_eq!(ready.spans(), [6..9]);
}

#[test]
fn should_make_room_with_the_pictures_a_save_replaced() {
    // Given a ready video that fills the room
    let mut ready = Ready::new(noise(0).bytes() * 7 / 2);
    ready.restart(3, false);
    for frame in 0..3 {
        ready.add(frame, frame.into(), Vec::new(), Some(noise(frame)), 0);
    }

    // When a save changes every frame, and they're drawn again
    ready.restart(3, true);
    for frame in 0..3 {
        ready.add(frame, u64::from(frame) + 10, Vec::new(), Some(noise(frame + 10)), 0);
    }

    // Then all are ready: the old ones, as near the playhead, went first
    assert_eq!(ready.spans(), [0..3]);
}

#[test]
fn should_make_room_with_the_pictures_past_a_shortened_videos_end() {
    // Given the last frames of a video that fill the room
    let mut ready = Ready::new(noise(0).bytes() * 7 / 2);
    ready.restart(6, false);
    for frame in 3..6 {
        ready.add(frame, frame.into(), Vec::new(), Some(noise(frame)), 3);
    }

    // When a save ends it before them
    ready.restart(3, true);
    for frame in 0..3 {
        ready.add(frame, frame.into(), Vec::new(), Some(noise(frame)), 0);
    }

    // Then what's left of it gets ready
    assert_eq!(ready.spans(), [0..3]);
}

#[test]
fn should_reload_on_scene_edit() {
    let dir = std::env::temp_dir().join(format!("gve-studio-reload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let src_dir = Path::new(SCENE).parent().unwrap();
    let scene_path = dir.join("scene.tsx");
    let orig = std::fs::read_to_string(SCENE).unwrap();
    std::fs::write(&scene_path, &orig).unwrap();
    std::fs::copy(src_dir.join("words.json"), dir.join("words.json")).unwrap();

    let RenderThread {
        requests,
        events,
        thread,
        ..
    } = worker::spawn(&scene_path, 1.5).unwrap();
    let first = next_sharp(&events);

    let edited = orig.replace("How GVE makes videos", "Reloaded title");
    std::fs::write(&scene_path, &edited).unwrap();
    let reloaded = next_sharp(&events);
    assert!(first.image.as_bytes(0) != reloaded.image.as_bytes(0));

    drop(requests);
    assert!(thread.join().is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A scene in its own temp folder: a card with a dot in it, and a box drawn 300 px right of
/// where it's laid out, on a black page.
fn boxes_scene(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gve-studio-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let scene = dir.join("scene.tsx");
    std::fs::write(
        &scene,
        r#"export const meta = { width: 400, height: 200, fps: 10, duration: 1 }
export default function Video() {
  return (
    <div class="size-full bg-black">
      <div id="card" class="absolute left-[20px] top-[20px] w-[200px] h-[100px] bg-white">
        <div id="dot" class="absolute left-[10px] top-[10px] size-[20px] bg-red-500" />
      </div>
      <div id="moved" class="absolute left-0 top-[150px] size-[40px] bg-blue-500" style={{ x: 300 }} />
    </div>
  )
}
"#,
    )
    .unwrap();
    scene
}

#[test]
fn should_find_the_innermost_element_under_a_point_on_a_still_frame() {
    let scene = boxes_scene("hit");
    let RenderThread {
        requests,
        events,
        thread,
        ..
    } = worker::spawn(&scene, 0.).unwrap();
    let still = next_sharp(&events);

    let at = |x: f32, y: f32| {
        still
            .target_at(point(px(x), px(y)))
            .map(|t| t.path.as_str())
    };
    for (x, y, hit) in [
        (40., 40., Some("#dot")),
        (100., 100., Some("#card")),
        // Where the moved box is drawn, not where it's laid out.
        (320., 170., Some("#moved")),
        (20., 170., None),
        // Only the page behind.
        (370., 20., None),
    ] {
        assert_eq!(at(x, y), hit, "at {x},{y}");
    }

    drop(requests);
    assert!(thread.join().is_ok());
    let _ = std::fs::remove_dir_all(scene.parent().unwrap());
}

#[test]
fn should_flag_elements_that_moved_resized_changed_text_or_appeared() {
    let target = |path: &str, x: f32, w: f32, text: Option<&str>| Target {
        path: path.to_owned(),
        bounds: Bounds::new(point(px(x), px(10.)), size(px(w), px(20.))),
        text: text.map(str::to_owned),
    };
    let before = [
        target("#moved", 0., 50., None),
        target("#resized", 0., 50., None),
        target("#retext", 0., 50., Some("Old")),
        target("#same", 0., 50., Some("Same")),
        target("#removed", 0., 50., None),
    ];
    let after = [
        target("#moved", 30., 50., None),
        target("#resized", 0., 80., None),
        target("#retext", 0., 50., Some("New")),
        target("#same", 0., 50., Some("Same")),
        target("#new", 90., 50., None),
    ];

    let flagged: Vec<_> = worker::changed_since(&before, &after)
        .map(|t| t.path.as_str())
        .collect();

    assert_eq!(flagged, ["#moved", "#resized", "#retext", "#new"]);
}

#[test]
fn should_not_flag_elements_whose_path_shifted_when_a_sibling_was_inserted() {
    let target = |path: &str, x: f32| Target {
        path: path.to_owned(),
        bounds: Bounds::new(point(px(x), px(10.)), size(px(40.), px(20.))),
        text: None,
    };
    let before = [target("div[0]", 0.), target("div[1]", 50.)];
    let after = [target("div[0]", 200.), target("div[1]", 0.), target("div[2]", 50.)];

    let flagged: Vec<_> = worker::changed_since(&before, &after)
        .map(|t| t.path.as_str())
        .collect();

    assert_eq!(flagged, ["div[0]"]);
}

/// Whether the scene loads again within `wait`.
fn loads(events: &Receiver<Event>, wait: Duration) -> bool {
    let end = Instant::now() + wait;
    while let Ok(event) = events.recv_timeout(end.saturating_duration_since(Instant::now())) {
        if matches!(event, Event::Loaded(_)) {
            return true;
        }
    }
    false
}

#[test]
fn should_reload_for_the_files_the_scene_uses_and_no_others() {
    // Given Studio on a scene that uses a module, text, and images, one missing like its media
    let scene = boxes_scene("uses");
    let file = |name: &str| scene.with_file_name(name);
    std::fs::write(file("lib.ts"), "export const size = 20").unwrap();
    std::fs::write(file("words.txt"), "hello").unwrap();
    std::fs::write(file("logo.svg"), "<svg viewBox=\"0 0 1 1\"/>").unwrap();
    let src = r#"import { size } from "./lib"
import words from "./words.txt"
export const meta = { width: 400, height: 200, fps: 10, duration: 1 }
export default () => (
  <div style={{ fontSize: size }}>
    {words}
    <img src="logo.svg" /><img src="missing.svg" />
    <video src="clip.mp4" muted /><audio src="voice.wav" />
  </div>
)"#;
    std::fs::write(&scene, src).unwrap();
    let studio = worker::spawn(&scene, 0.).unwrap();
    let loads = |wait| loads(&studio.events, wait);
    // Drawn, or failed for a missing file: either way the frame's files are known.
    let drawn = || drop(picture(&studio.ready, 0));
    assert!(loads(Duration::from_secs(60)));
    drawn();

    // When files it doesn't use change, then it doesn't reload
    for name in ["studio.log", "studio.txt", "out.mp4", "other.tsx"] {
        std::fs::write(file(name), "new").unwrap();
    }
    assert!(!loads(Duration::from_millis(1500)));

    // When one it uses changes, or a missing one is created, then it does
    std::fs::create_dir(file("fonts")).unwrap();
    assert!(loads(Duration::from_secs(10)), "fonts");
    for name in [
        "lib.ts",
        "words.txt",
        "logo.svg",
        "missing.svg",
        "clip.mp4",
        "voice.wav",
        "fonts/new.ttf",
        "fonts/new.ttf",
    ] {
        drawn();
        let mut text = std::fs::read_to_string(file(name)).unwrap_or_default();
        text.push('\n');
        std::fs::write(file(name), text).unwrap();
        assert!(loads(Duration::from_secs(10)), "{name}");
    }

    // When a file appears that "./lib" now means instead of lib.ts, then it reloads
    std::fs::write(file("lib.tsx"), "export const size = 30").unwrap();
    assert!(loads(Duration::from_secs(10)), "lib.tsx");

    drop(studio.requests);
    assert!(studio.thread.join().is_ok());
    let _ = std::fs::remove_dir_all(scene.parent().unwrap());
}

#[test]
fn should_load_a_broken_scene_once_the_module_it_misses_exists() {
    // Given Studio started on a scene that imports a missing module
    let scene = boxes_scene("misses");
    let src = std::fs::read_to_string(&scene).unwrap();
    std::fs::write(&scene, format!("import './parts/title'\n{src}")).unwrap();
    let studio = worker::spawn(&scene, 0.).unwrap();
    while !matches!(studio.events.recv().unwrap(), Event::Failed(_)) {}

    // When something else is written, then it doesn't try again
    std::fs::write(scene.with_file_name("studio.txt"), "new").unwrap();
    let again = studio.events.recv_timeout(Duration::from_millis(1500));
    assert!(again.is_err());

    // When the module is created, then it loads
    std::fs::create_dir(scene.with_file_name("parts")).unwrap();
    std::fs::write(scene.with_file_name("parts/title.tsx"), "export {}").unwrap();
    assert!(loads(&studio.events, Duration::from_secs(10)));

    drop(studio.requests);
    assert!(studio.thread.join().is_ok());
    let _ = std::fs::remove_dir_all(scene.parent().unwrap());
}

#[cfg(unix)]
#[test]
fn should_reload_for_workspace_packages_and_ones_being_installed() {
    // Given a scene that imports a package linked from the project, and one not installed yet
    let scene = boxes_scene("packages");
    let file = |name: &str| scene.with_file_name(name);
    let write = |name: &str, text: &str| {
        std::fs::create_dir_all(file(name).parent().unwrap()).unwrap();
        std::fs::write(file(name), text).unwrap();
    };
    write("packages/ours/package.json", r#"{ "main": "index.ts" }"#);
    write("packages/ours/index.ts", "export default 1");
    std::fs::create_dir(file("node_modules")).unwrap();
    std::os::unix::fs::symlink("../packages/ours", file("node_modules/ours")).unwrap();
    let src = std::fs::read_to_string(&scene).unwrap();
    std::fs::write(&scene, format!("import 'ours'\nimport 'theirs'\n{src}")).unwrap();
    let studio = worker::spawn(&scene, 0.).unwrap();
    let fails = || while !matches!(studio.events.recv().unwrap(), Event::Failed(_)) {};
    fails();

    // When it's installed file by file, then it loads once the last one is there
    std::fs::create_dir(file("node_modules/theirs")).unwrap();
    write("node_modules/theirs/package.json", r#"{ "main": "index.js" }"#);
    fails();
    write("node_modules/theirs/index.js", "export default");
    fails();
    write("node_modules/theirs/index.js", "export default 2");
    assert!(loads(&studio.events, Duration::from_secs(10)), "installed");

    // When the linked package's code is saved, then it reloads
    write("packages/ours/index.ts", "export default 10");
    assert!(loads(&studio.events, Duration::from_secs(10)), "workspace");

    drop(studio.requests);
    assert!(studio.thread.join().is_ok());
    let _ = std::fs::remove_dir_all(scene.parent().unwrap());
}

#[test]
fn should_keep_the_frame_before_a_reload_until_the_playhead_moves() {
    // Given Studio paused on a frame
    let scene = boxes_scene("before");
    let RenderThread {
        requests,
        events,
        thread,
        ..
    } = worker::spawn(&scene, 0.).unwrap();
    let first = next_sharp(&events);
    assert!(first.before.is_none(), "nothing before the first load");

    // When a save moves one box
    let src = std::fs::read_to_string(&scene).unwrap();
    std::fs::write(&scene, src.replace("x: 300", "x: 200")).unwrap();
    let reloaded = next_sharp(&events);

    // Then the frame keeps the one shown before, and only the moved box changed
    let before = reloaded
        .before
        .as_ref()
        .expect("the frame before the reload");
    assert!(before.image.as_bytes(0) == first.image.as_bytes(0));
    let moved = reloaded
        .targets
        .iter()
        .find(|t| t.path == "#moved")
        .unwrap();
    assert_eq!(before.changed, [moved.bounds]);

    // And another frame has no "before": it's for the frame that was on screen
    requests.send(want(5, Mode::Still)).unwrap();
    assert!(next_sharp(&events).before.is_none());

    drop(requests);
    assert!(thread.join().is_ok());
    let _ = std::fs::remove_dir_all(scene.parent().unwrap());
}

#[test]
fn should_show_the_error_of_a_broken_save() {
    // Given Studio on a scene
    let scene = boxes_scene("broken");
    let RenderThread {
        requests,
        events,
        thread,
        ..
    } = worker::spawn(&scene, 0.).unwrap();
    next_sharp(&events);

    // When a save breaks it
    let src = std::fs::read_to_string(&scene).unwrap();
    std::fs::write(&scene, src.replace("export default ", "")).unwrap();

    // Then its error shows, though a failed reload waits a poll for the rest of a save first
    let error = loop {
        match events.recv_timeout(Duration::from_secs(10)) {
            Ok(Event::Failed(error)) => break error,
            Ok(Event::Loaded(_) | Event::Notes(_)) => {}
            Ok(Event::Frame(_)) => panic!("a frame from a broken scene"),
            Err(e) => panic!("no error: {e}"),
        }
    };
    assert!(error.contains("default export"), "{error}");

    drop(requests);
    assert!(thread.join().is_ok());
    let _ = std::fs::remove_dir_all(scene.parent().unwrap());
}

#[test]
fn should_keep_a_frames_error_with_that_frame() {
    // Given a scene that throws from 0.5 s on
    let scene = boxes_scene("throws");
    let src = std::fs::read_to_string(&scene).unwrap().replace(
        "export default function Video() {",
        "export default function Video({ t }) { if (t >= 0.5) throw new Error('too late')",
    );
    std::fs::write(&scene, src).unwrap();
    let studio = worker::spawn(&scene, 0.).unwrap();
    next_sharp(&studio.events);

    // When the playhead goes there
    studio.requests.send(want(7, Mode::Still)).unwrap();
    let error = picture(&studio.ready, 7).err().expect("it can't be drawn");

    // Then that frame says why, and drawing ahead goes on past it and the others
    assert!(error.contains("too late"), "{error}");
    studio.requests.send(want(2, Mode::Still)).unwrap();
    assert!(picture(&studio.ready, 4).is_ok());
    wait_ready(&studio.ready);

    drop(studio.requests);
    assert!(studio.thread.join().is_ok());
    let _ = std::fs::remove_dir_all(scene.parent().unwrap());
}

#[test]
fn should_reload_notes_when_the_file_changes_without_reloading_the_scene() {
    // Given Studio on a scene without notes
    let scene = boxes_scene("notes");
    let RenderThread {
        requests,
        events,
        thread,
        ..
    } = worker::spawn(&scene, 0.).unwrap();
    assert!(matches!(
        events.recv_timeout(Duration::from_secs(60)),
        Ok(Event::Notes(Ok(notes))) if notes.is_empty()
    ));
    next_sharp(&events);

    // When the agent writes the notes file
    let json = r#"{ "notes": [{ "id": "n1", "t": 0.5, "x": 1, "y": 2, "note": "later" }] }"#;
    std::fs::write(notes::path(&scene), json).unwrap();

    // Then the notes arrive, and nothing else: the scene doesn't reload
    match events.recv_timeout(Duration::from_secs(10)) {
        Ok(Event::Notes(Ok(notes))) => assert_eq!(notes[0].note, "later"),
        _ => panic!("expected the new notes first"),
    }
    assert!(events.recv_timeout(Duration::from_millis(1500)).is_err());

    drop(requests);
    assert!(thread.join().is_ok());
    let _ = std::fs::remove_dir_all(scene.parent().unwrap());
}

#[test]
fn should_seek_to_the_frame_a_time_starts() {
    // 2.2 * 25 and 8.3 * 30 land just above a whole frame (55.00000000000001).
    for (t, fps, frame) in [
        (2.2, 25., 55),
        (8.3, 30., 249),
        (2.2, 30., 66),
        (0., 30., 0),
        (1., 29.97, 30),
    ] {
        assert_eq!(first_frame(t, fps), frame, "t={t} at {fps} fps");
    }
}

#[test]
fn should_letterbox_the_frame_on_whole_pixels() {
    // A 16:9 video in a taller area: full width, centred vertically.
    let area = Bounds::new(point(px(16.), px(60.)), size(px(1001.), px(700.)));
    let at = fit(size(1920., 1080.), area);
    assert_eq!(
        at,
        Bounds::new(point(px(16.), px(129.)), size(px(1001.), px(563.)))
    );
}

#[test]
fn should_show_times_as_minutes_seconds_and_hundredths() {
    for (t, shown) in [
        (0., "00:00.00"),
        (95. / 30., "00:03.17"),
        (59.999, "01:00.00"),
        (754.5, "12:34.50"),
    ] {
        assert_eq!(clock(t), shown, "t={t}");
    }
}

#[test]
fn should_space_ruler_labels_so_they_fit() {
    // (duration, timeline width) → seconds between labels
    for (duration, width, step) in [
        (19., 1248., 1.),
        (19., 600., 2.),
        (600., 1248., 30.),
        (1., 0., 600.),
    ] {
        assert_eq!(
            label_step(duration, width),
            step,
            "{duration} s on {width} px"
        );
    }
}

#[test]
fn should_stack_overlapping_section_bars_in_rows() {
    // a 1–4 s, b a frame, c 3–6 s overlaps a, d 4–5 s starts where a ends, e 6–7 s after c.
    let notes: Vec<notes::Note> = serde_json::from_str(
        r#"[
            {"id": "a", "t": 1, "until": 4, "x": 0, "y": 0, "note": ""},
            {"id": "b", "t": 2, "x": 0, "y": 0, "note": ""},
            {"id": "c", "t": 3, "until": 6, "x": 0, "y": 0, "note": ""},
            {"id": "d", "t": 4, "until": 5, "x": 0, "y": 0, "note": ""},
            {"id": "e", "t": 6, "until": 7, "x": 0, "y": 0, "note": ""}
        ]"#,
    )
    .unwrap();
    assert_eq!(section_rows(&notes), (vec![0, 0, 1, 0, 0], 2));
    assert_eq!(section_rows(&[]), (vec![], 0));
}

#[test]
fn should_seek_to_the_frame_where_a_notes_pin_shows() {
    // A note's card seeks to its nearest frame, the one its pin is drawn on, even past the end.
    for (t, fps, duration, frame) in [(1.01, 29.97, 4.0, 30), (1.99, 30.0, 2.0, 59), (-0.2, 30.0, 2.0, 0)] {
        let meta = Meta { width: 64, height: 64, fps, duration, motion_blur: None };
        assert_eq!(note_frame(t, meta), frame, "t={t} at {fps} fps");
    }
}

#[test]
fn should_leave_studio_keys_to_the_note_field_while_typing() {
    let keymap = Keymap::new(bindings());
    let studio = KeyContext::parse("Studio").unwrap();
    let field = KeyContext::parse("NoteField").unwrap();
    let action = |key: &'static str, contexts: &[KeyContext]| {
        let (found, _) = keymap.bindings_for_input(&[Keystroke::parse(key).unwrap()], contexts);
        found.first().map(|b| b.action().name())
    };
    for (key, outside, typing) in [
        ("space", "studio::PlayPause", None),
        ("l", "studio::ToggleLoop", None),
        ("n", "studio::ToggleNotes", None),
        ("escape", "studio::ClearSection", Some("note_field::Cancel")),
        ("left", "studio::StepBack", Some("note_field::Left")),
        ("home", "studio::JumpStart", Some("note_field::Home")),
    ] {
        assert_eq!(
            action(key, std::slice::from_ref(&studio)),
            Some(outside),
            "{key}"
        );
        let typed = action(key, &[studio.clone(), field.clone()]);
        assert_eq!(typed, typing, "{key} while typing");
    }
}

#[test]
fn should_select_the_frames_between_where_a_drag_starts_and_ends() {
    // A 10 s, 30 fps video on a 1000 px timeline 16 px from the window's edge: 100 px a second.
    let meta = Meta {
        width: 64,
        height: 64,
        fps: 30.,
        duration: 10.,
        motion_blur: None,
    };
    let timeline = Bounds::new(point(px(16.), px(600.)), size(px(1000.), px(80.)));
    let drag = |from: f32, to: f32| {
        let frame = |x: f32| frame_at(px(16. + x), timeline, meta);
        Section::between(frame(from), frame(to))
    };
    for (from, to, frames) in [
        (100., 200., Some((30, 60))),
        // The frame under the pointer, not the nearest boundary.
        (101.5, 198.9, Some((30, 59))),
        // Leftwards.
        (200., 100., Some((30, 60))),
        // Past both ends: the first frame to the last.
        (-50., 1200., Some((0, 299))),
        // Within one frame: a click, not a section.
        (100., 102., None),
    ] {
        let section = frames.map(|(from, to)| Section { from, to });
        assert_eq!(drag(from, to), section, "{from} → {to} px");
    }
}

#[test]
fn should_loop_inside_the_section_and_stop_at_the_end_without_looping() {
    let section = Section { from: 90, to: 150 };
    let whole = Section { from: 0, to: 299 };
    for (frame, looped, next) in [
        (120, Some(section), Next::Play(120)),
        (150, Some(section), Next::Play(150)),
        (151, Some(section), Next::Wrap(90)),
        // Started before the section: plays into it.
        (30, Some(section), Next::Play(30)),
        (300, Some(whole), Next::Wrap(0)),
        // Not looping: on past any section, to a stop on the last frame.
        (151, None, Next::Play(151)),
        (300, None, Next::Stop(299)),
    ] {
        assert_eq!(
            advance(frame, looped, 299),
            next,
            "{frame} looping {looped:?}"
        );
    }
}
