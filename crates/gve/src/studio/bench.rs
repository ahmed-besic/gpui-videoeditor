//! `gve studio-bench <scene.tsx>` (hidden, for `scripts/bench-check`): times Studio's render
//! thread without a window. It saves the scene to time reloads, and puts the text back after.

use std::{
    fs,
    path::Path,
    sync::mpsc::{Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail};
use serde::Serialize;

use super::{
    TICK,
    worker::{self, Event, FAST_POLL, RenderThread, Want},
};
use crate::js::Meta;

/// Samples per measure; the median is reported.
const RUNS: u32 = 15;
/// Paused frames are ~12 ms and noisy: a median of 45 (the same 15 frames, three times) holds
/// a build against itself within a few percent.
const FRAMES: u32 = 45;
/// How long playback runs.
const PLAY: Duration = Duration::from_secs(3);
/// The size Studio's default window (1280×800 on a 1× display) previews a 1080p video at.
const PREVIEW: f32 = 0.75;

#[derive(Serialize)]
pub struct Timings {
    /// A save, until the repainted frame arrives.
    reload_ms: f64,
    /// One full-size frame requested while paused, until it arrives.
    frame_ms: f64,
    /// Frames delivered per second while playing in real time.
    playback_fps: f64,
}

pub fn run(scene: &Path) -> Result<Timings> {
    let original = fs::read(scene).with_context(|| format!("reading {}", scene.display()))?;
    let timings = measure(scene, &original);
    fs::write(scene, &original).with_context(|| format!("restoring {}", scene.display()))?;
    timings
}

fn measure(scene: &Path, original: &[u8]) -> Result<Timings> {
    let RenderThread {
        requests,
        events,
        thread,
    } = worker::spawn(scene)?;
    let meta = loop {
        if let Event::Loaded(meta) = next(&events)? {
            break meta;
        }
    };
    next_frame(&events)?;
    let middle = meta.total_frames() / 2;

    let frame_ms = median(FRAMES, |i| {
        let start = Instant::now();
        // A paused frame: full size, with its element boxes, as Studio draws it.
        requests.send(Want::Still(middle + i % RUNS))?;
        next_frame(&events)?;
        Ok(ms(start))
    })?;

    // Saved like an editor does (write aside, rename over), so the watcher never sees a half-
    // written file. The dot name keeps the temp file out of the project scan.
    let aside = scene.with_file_name(".gve-studio-bench.tmp");
    let reload_ms = median(RUNS, |i| {
        let mut text = original.to_vec();
        text.extend(format!("\n// studio-bench save {i}\n").bytes());
        fs::write(&aside, text)?;
        // The watcher looks every FAST_POLL, on a clock that starts when it saw the last save.
        // Saving right after the frame would always land at the same point on it; spreading the
        // saves over one poll makes them wait as long as saves at any moment do.
        thread::sleep(FAST_POLL.mul_f64((f64::from(i) + 0.5) / f64::from(RUNS)));
        let start = Instant::now();
        fs::rename(&aside, scene)?;
        next_frame(&events)?;
        Ok(ms(start))
    })?;

    let playback_fps = playback(meta, &requests, &events)?;
    drop(requests);
    thread
        .join()
        .map_err(|_| anyhow::anyhow!("the render thread panicked"))?;
    Ok(Timings {
        reload_ms,
        frame_ms,
        playback_fps,
    })
}

/// Plays from the start like Studio does: each tick asks for the frame the clock is on, and the
/// render thread skips frames it's too late for.
fn playback(meta: Meta, requests: &Sender<Want>, events: &Receiver<Event>) -> Result<f64> {
    let last = meta.total_frames() - 1;
    let mut sent = None;
    let mut shown = 0;
    let start = Instant::now();
    while start.elapsed() < PLAY {
        let frame = ((start.elapsed().as_secs_f64() * meta.fps) as u32).min(last);
        if sent != Some(frame) {
            requests.send(Want::Moving {
                frame,
                scale: PREVIEW,
            })?;
            sent = Some(frame);
        }
        match events.recv_timeout(TICK) {
            Ok(Event::Frame(_)) => shown += 1,
            Ok(Event::Failed(e)) => bail!(e),
            Ok(Event::Loaded(_) | Event::Notes(_)) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => bail!("the render thread stopped"),
        }
    }
    Ok(f64::from(shown) / start.elapsed().as_secs_f64())
}

fn next(events: &Receiver<Event>) -> Result<Event> {
    match events.recv_timeout(Duration::from_secs(60)) {
        Ok(Event::Failed(e)) => bail!(e),
        Ok(event) => Ok(event),
        Err(_) => bail!("the render thread didn't answer"),
    }
}

fn next_frame(events: &Receiver<Event>) -> Result<()> {
    while !matches!(next(events)?, Event::Frame(_)) {}
    Ok(())
}

fn median(runs: u32, mut sample: impl FnMut(u32) -> Result<f64>) -> Result<f64> {
    let mut samples = (0..runs).map(&mut sample).collect::<Result<Vec<_>>>()?;
    samples.sort_by(f64::total_cmp);
    Ok(samples[samples.len() / 2])
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1e3
}
