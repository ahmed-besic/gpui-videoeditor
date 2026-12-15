use std::{path::Path, sync::mpsc::Receiver, time::Duration};

use super::{
    first_frame,
    worker::{self, Event, Frame, RenderThread, Want},
};
use crate::{js::Scene, render::Renderer};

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
            Event::Loaded(_) => {}
            Event::Failed(e) => panic!("{e}"),
        }
    }
}

#[test]
fn should_show_the_exported_frame_when_paused_after_a_preview() {
    // Given Studio's render thread, which drew a smaller preview of the frame first
    let RenderThread {
        requests,
        events,
        thread,
    } = worker::spawn(Path::new(SCENE)).unwrap();
    next_frame(&events);
    requests
        .send(Want {
            frame: 150,
            scale: 0.5,
        })
        .unwrap();
    let preview = next_frame(&events);
    assert_eq!(preview.image.size(0).width.0, 960);

    // When it draws the paused frame at full size
    requests
        .send(Want {
            frame: 150,
            scale: 1.0,
        })
        .unwrap();
    let paused = next_frame(&events);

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
