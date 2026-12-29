//! `gve studio-bench <scene.tsx>` (hidden, for `scripts/bench-check`): times what a person waits
//! for in Studio, without a window: the render thread's answers, and the frames it has ready. It
//! saves the scene to time reloads, and puts the text back after.

use std::{
    fs,
    path::Path,
    sync::mpsc::RecvTimeoutError,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow, bail};
use serde::Serialize;

use super::{
    TICK,
    ready::lock,
    worker::{self, Event, FAST_POLL, Mode, RenderThread, Want},
};
use crate::js::Meta;

/// Samples per measure; the median is reported.
const RUNS: u32 = 15;
/// How long playback runs.
const PLAY: Duration = Duration::from_secs(3);
/// The size Studio's default window (1280×800 on a 1× display) previews a 1080p video at.
const PREVIEW: f32 = 0.5;

#[derive(Serialize)]
pub struct Timings {
    /// Studio's start, until its first picture.
    first_ms: f64,
    /// A save that changes every frame, until the new frame shows.
    reload_ms: f64,
    /// The same save, until the frame is at full size.
    reload_sharp_ms: f64,
    /// A save that changes nothing on the frame, until it's at full size again.
    reload_same_ms: f64,
    /// Another frame while paused, until it shows. The render thread is drawing ahead.
    frame_ms: f64,
    /// The same, until it's at full size.
    frame_sharp_ms: f64,
    /// Frames shown per second when playing right after such a save, with nothing ready yet.
    playback_fps: f64,
    /// Playing the same seconds again.
    replay_fps: f64,
    /// One frame back over what was played, until it shows.
    scrub_back_ms: f64,
    /// A save, until every frame there's room for is ready, and how many that is.
    ready_s: f64,
    ready_frames: u32,
}

pub fn run(scene: &Path) -> Result<Timings> {
    let original = fs::read_to_string(scene).with_context(|| format!("reading {}", scene.display()))?;
    let timings = measure(scene, &original);
    fs::write(scene, &original).with_context(|| format!("restoring {}", scene.display()))?;
    timings
}

fn measure(scene: &Path, original: &str) -> Result<Timings> {
    let start = Instant::now();
    let studio = Studio(worker::spawn(scene, 0.)?);
    let meta = loop {
        if let Event::Loaded(meta) = studio.next()? {
            break meta;
        }
    };
    studio.shows(0, Sharp::No)?;
    let first_ms = ms(start);

    let mut frame_sharp = Vec::new();
    let frame_ms = median(RUNS, |i| {
        // Far enough apart that the last one's drawing ahead hasn't got there.
        let frame = (i * 7 + 3) * meta.total_frames() / (RUNS * 7 + 3);
        let start = Instant::now();
        studio.want(frame, Mode::Still)?;
        let shown = studio.shows(frame, Sharp::No)?;
        let first = ms(start);
        if shown == Sharp::No {
            studio.shows(frame, Sharp::Yes)?;
        }
        frame_sharp.push(ms(start));
        Ok(first)
    })?;

    // Saved like an editor does (write aside, rename over), so the watcher never sees a half-
    // written file. The dot name keeps the temp file out of the project scan.
    let aside = scene.with_file_name(".gve-studio-bench.tmp");
    let save = |i: u32, text: String| -> Result<Instant> {
        fs::write(&aside, text)?;
        // An agent's next save doesn't come right as the last one's frame shows.
        thread::sleep(Duration::from_millis(300));
        // The watcher looks every FAST_POLL, on a clock that starts when it saw the last save.
        // Saving right after the frame would always land at the same point on it; spreading the
        // saves over one poll makes them wait as long as saves at any moment do.
        thread::sleep(FAST_POLL.mul_f64((f64::from(i % RUNS) + 0.5) / f64::from(RUNS)));
        let start = Instant::now();
        fs::rename(&aside, scene)?;
        studio.reloads()?;
        Ok(start)
    };
    let frame = meta.total_frames() / 2;
    studio.want(frame, Mode::Still)?;
    studio.shows(frame, Sharp::Yes)?;
    let mut sharp = Vec::new();
    let reload_ms = median(RUNS, |i| {
        let start = save(i, with_dot(original, i))?;
        let shown = studio.shows(frame, Sharp::No)?;
        let first = ms(start);
        if shown == Sharp::No {
            studio.shows(frame, Sharp::Yes)?;
        }
        sharp.push(ms(start));
        Ok(first)
    })?;
    let reload_same_ms = median(RUNS, |i| {
        let start = save(i, with_dot(original, RUNS - 1) + &format!("\n// save {i}\n"))?;
        studio.shows(frame, Sharp::Yes)?;
        Ok(ms(start))
    })?;

    studio.want(0, Mode::Still)?;
    studio.shows(0, Sharp::Yes)?;
    save(0, with_dot(original, RUNS))?;
    let playback_fps = studio.play(meta)?;
    let replay_fps = studio.play(meta)?;
    let played = ((PLAY.as_secs_f64() * meta.fps) as u32).min(meta.total_frames());
    let scrub_back_ms = median(played.min(RUNS), |i| {
        let start = Instant::now();
        let frame = played - 1 - i;
        studio.want(frame, Mode::Scrub)?;
        studio.shows(frame, Sharp::No)?;
        Ok(ms(start))
    })?;

    studio.want(0, Mode::Still)?;
    let start = save(0, with_dot(original, RUNS + 1))?;
    // A video too long to keep whole stops short of it: done is when no frame came for a second.
    let (mut frames, mut last) = (0, start);
    while frames < meta.total_frames() && last.elapsed() < Duration::from_secs(1) {
        thread::sleep(TICK);
        let now = lock(&studio.0.ready).spans().iter().map(|s| s.end - s.start).sum();
        if now != frames {
            (frames, last) = (now, Instant::now());
        }
    }
    let ready_s = (last - start).as_secs_f64();

    let RenderThread {
        requests, thread, ..
    } = studio.0;
    drop(requests);
    thread
        .join()
        .map_err(|_| anyhow!("the render thread panicked"))?;
    Ok(Timings {
        first_ms,
        reload_ms,
        reload_sharp_ms: median_of(sharp),
        reload_same_ms,
        frame_ms,
        frame_sharp_ms: median_of(frame_sharp),
        playback_fps,
        replay_fps,
        scrub_back_ms,
        ready_s,
        ready_frames: frames,
    })
}

/// The scene with a small square over it, elsewhere for each `i`: a save that changes every frame.
fn with_dot(original: &str, i: u32) -> String {
    original.replacen("\nexport default ", "\nconst BenchedScene = ", 1)
        + &format!(
            "\nexport default (props) => <div class=\"relative size-full\"><BenchedScene {{...props}} />\
             <div class=\"absolute top-0 size-2 bg-white\" style={{{{ left: {} }}}} /></div>\n",
            i * 10
        )
}

#[derive(Clone, Copy, PartialEq)]
enum Sharp {
    Yes,
    No,
}

/// What Studio's window does with the render thread.
struct Studio(RenderThread);

impl Studio {
    fn want(&self, frame: u32, mode: Mode) -> Result<()> {
        let scale = PREVIEW;
        Ok(self.0.requests.send(Want { frame, scale, mode })?)
    }

    fn next(&self) -> Result<Event> {
        match self.0.events.recv_timeout(Duration::from_secs(60)) {
            Ok(Event::Failed(e)) => bail!(e),
            Ok(event) => Ok(event),
            Err(_) => bail!("the render thread didn't answer"),
        }
    }

    fn reloads(&self) -> Result<()> {
        while !matches!(self.next()?, Event::Loaded(_)) {}
        Ok(())
    }

    /// Unpacks the last ready frame from `from` to `to`; its number.
    fn ready(&self, from: u32, to: u32) -> Result<Option<u32>> {
        let found = lock(&self.0.ready).latest(from..=to);
        let Some((frame, picture)) = found else {
            return Ok(None);
        };
        picture.map_err(|e| anyhow!(e))?.0.unpack()?;
        Ok(Some(frame))
    }

    /// Waits until `frame` shows: drawn now or ready, or at full size. A machine that's fast
    /// enough shows it at full size at once; returns whether it did.
    fn shows(&self, frame: u32, sharp: Sharp) -> Result<Sharp> {
        loop {
            if sharp == Sharp::No && self.ready(frame, frame)?.is_some() {
                return Ok(Sharp::No);
            }
            match self.0.events.recv_timeout(Duration::from_millis(1)) {
                Ok(Event::Frame(f)) if f.index == frame && f.sharp => return Ok(Sharp::Yes),
                Ok(Event::Frame(f)) if f.index == frame && sharp == Sharp::No => {
                    return Ok(Sharp::No);
                }
                Ok(Event::Failed(e)) => bail!(e),
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => bail!("the render thread stopped"),
            }
        }
    }

    /// Plays from the start in real time, showing what's ready on each tick; frames per second.
    fn play(&self, meta: Meta) -> Result<f64> {
        let last = meta.total_frames() - 1;
        let (mut sent, mut up, mut shown) = (None, None, 0);
        let start = Instant::now();
        while start.elapsed() < PLAY {
            let frame = ((start.elapsed().as_secs_f64() * meta.fps) as u32).min(last);
            if sent != Some(frame) {
                self.want(frame, Mode::Play)?;
                sent = Some(frame);
            }
            let from = up.map_or(frame, |up| frame.min(up + 1));
            if up != Some(frame)
                && let Some(ready) = self.ready(from, frame)?
            {
                up = Some(ready);
                shown += 1;
            }
            thread::sleep(TICK);
        }
        Ok(f64::from(shown) / start.elapsed().as_secs_f64())
    }
}

fn median(runs: u32, sample: impl FnMut(u32) -> Result<f64>) -> Result<f64> {
    Ok(median_of((0..runs).map(sample).collect::<Result<_>>()?))
}

fn median_of(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1e3
}
