//! Frame-accurate video decoding through one long-lived `ffmpeg … -f rawvideo -` process.
//!
//! On open, ffprobe lists every packet's pts (demux only, no decode), so each frame index has an
//! exact presentation time. Which frame shows at `t`:
//! - CFR (every pts sits within half a frame of `index / r_frame_rate`): frame
//!   `floor((t - first_pts) * fps + 1e-6)`, so millisecond-rounded container timestamps
//!   (WebM/MKV) never shift a boundary.
//! - VFR: the last frame whose pts is `<= t` (the frame on screen at `t`).
//!
//! Either way the index is clamped to the first and last frame, so times past the end hold the
//! last frame.
//!
//! A thread reads the frames ahead, so decoding overlaps with drawing.
//!
//! ffmpeg runs with `-copyts` and reports each frame's original pts on stderr before writing its
//! pixels, so every frame read is identified by its pts, never by counting. Forward requests read
//! and drop frames up to the target. A backward request, or a jump past a keyframe more than
//! `RESPAWN_JUMP` frames ahead, restarts ffmpeg with an accurate `-ss` halfway between the target
//! and the previous frame. Containers without an index (MPEG-TS) can land late; then the seek
//! backs off and retries. Rotation is applied by ffmpeg's autorotate before scaling, so `size`
//! is in display orientation.

use std::{
    io::{BufRead as _, BufReader, Read as _},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, mpsc},
    thread,
};

use anyhow::{Context as _, Result, bail};
use gpui::{ImageFrame, RenderImage};
use serde::Deserialize;

use super::{ffprobe, rational, require_ffmpeg};

/// Forward jumps up to this many frames read through instead of respawning (spawning costs
/// about as much as decoding a few frames, and intra-only codecs have a keyframe on every frame).
const RESPAWN_JUMP: usize = 12;

/// Prefix of the per-frame pts lines ffmpeg writes to stderr.
const PTS_LINE: &str = "gve-pts ";

pub struct VideoDecoder {
    path: PathBuf,
    size: (u32, u32),
    /// Each frame's pts in stream ticks, ascending.
    ticks: Vec<i64>,
    /// The file's start in stream ticks: media time 0.
    origin: i64,
    /// Seconds per tick.
    tick: f64,
    /// Indices of keyframes, ascending.
    keyframes: Vec<usize>,
    /// The frame rate when the stream is constant-rate.
    cfr: Option<f64>,
    stream: Option<Stream>,
    /// The frame last returned, by target index.
    current: Option<(usize, Arc<RenderImage>)>,
}

struct Stream {
    child: Child,
    /// The frames after `last`, by pts. A thread reads them from ffmpeg ahead of time.
    frames: mpsc::Receiver<(i64, Arc<RenderImage>)>,
    /// Seek position in seconds (0 when decoding from the start).
    seek: f64,
    /// Index the process was started for.
    start: usize,
    /// The last frame read; the pipe continues after it.
    last: Option<(usize, Arc<RenderImage>)>,
    ended: bool,
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl VideoDecoder {
    /// Opens the first video stream; frames come out scaled to `size` (display orientation).
    pub fn open(path: &Path, size: (u32, u32)) -> Result<Self> {
        #[derive(Deserialize)]
        struct Probe {
            #[serde(default)]
            packets: Vec<Packet>,
            #[serde(default)]
            streams: Vec<TimeBase>,
            format: Start,
        }
        #[derive(Deserialize)]
        struct Packet {
            pts: Option<i64>,
            flags: String,
        }
        #[derive(Deserialize)]
        struct TimeBase {
            time_base: String,
            r_frame_rate: String,
        }
        #[derive(Deserialize)]
        struct Start {
            start_time: Option<String>,
        }

        if size.0 == 0 || size.1 == 0 {
            bail!("video target size must be positive");
        }
        require_ffmpeg()?;
        let probe: Probe = ffprobe(
            path,
            &[
                "-select_streams",
                "v:0",
                "-show_entries",
                "packet=pts,flags:stream=time_base,r_frame_rate:format=start_time",
            ],
        )?;
        let Some(stream) = probe.streams.first() else {
            bail!("{} has no video stream", path.display());
        };
        let tick = rational(&stream.time_base).context("ffprobe time_base")?;
        // In stream ticks, so a stream starting at the file's start has time 0 exactly.
        let origin = probe
            .format
            .start_time
            .and_then(|s| s.parse::<f64>().ok())
            .map_or(0, |s| (s / tick).round() as i64);
        // Decoders drop packets flagged discard ('D'), so they aren't frames.
        let mut packets = probe
            .packets
            .iter()
            .filter(|p| !p.flags.contains('D'))
            .map(|p| Some((p.pts?, p.flags.starts_with('K'))))
            .collect::<Option<Vec<_>>>()
            .with_context(|| format!("{} has frames without timestamps", path.display()))?;
        if packets.is_empty() {
            bail!("{} has no video frames", path.display());
        }
        packets.sort_unstable();
        let ticks: Vec<i64> = packets.iter().map(|(pts, _)| *pts).collect();
        let keyframes = packets
            .iter()
            .enumerate()
            .filter_map(|(i, (_, key))| key.then_some(i))
            .collect();
        let cfr = rational(&stream.r_frame_rate).filter(|fps| {
            ticks
                .iter()
                .enumerate()
                .all(|(i, &t)| ((t - ticks[0]) as f64 * tick * fps).round() == i as f64)
        });
        Ok(Self {
            path: path.to_owned(),
            size,
            ticks,
            origin,
            tick,
            keyframes,
            cfr,
            stream: None,
            current: None,
        })
    }

    /// The frame on screen at media time `t` (seconds). The same image while it stays on screen.
    pub fn frame_at(&mut self, t: f64) -> Result<Arc<RenderImage>> {
        let target = self.index(t);
        if let Some((index, frame)) = &self.current
            && *index == target
        {
            return Ok(frame.clone());
        }
        let reuse = self.stream.as_ref().is_some_and(|s| {
            let position = s.last.as_ref().map_or(s.start, |(i, _)| i + 1);
            let keyframe = self.keyframes.partition_point(|&k| k <= target);
            let keyframe = keyframe.checked_sub(1).map_or(0, |i| self.keyframes[i]);
            position <= target && (keyframe <= position || target - position <= RESPAWN_JUMP)
        });
        if !reuse {
            self.stream = Some(self.spawn(target, 0.0)?);
        }
        let mut backoff = 1.0;
        let frame = loop {
            let fresh = self.stream.as_ref().is_some_and(|s| s.last.is_none());
            let frame = self.read_until(target)?;
            let stream = self.stream.as_ref().context("no ffmpeg stream")?;
            // A seek that landed after the target (or past the end): start earlier.
            let late = frame.as_ref().is_none_or(|(i, _)| *i > target);
            if fresh && late && stream.seek > 0.0 {
                self.stream = Some(self.spawn(target, backoff)?);
                backoff *= 4.0;
                continue;
            }
            match frame {
                Some((_, frame)) => break frame,
                None => bail!("ffmpeg decoded no frames from {}", self.path.display()),
            }
        };
        self.current = Some((target, frame.clone()));
        Ok(frame)
    }

    fn time(&self, index: usize) -> f64 {
        (self.ticks[index] - self.origin) as f64 * self.tick
    }

    fn index(&self, t: f64) -> usize {
        let last = self.ticks.len() - 1;
        let index = match self.cfr {
            // Saturating cast: negative (and NaN) become 0.
            Some(fps) => ((t - self.time(0)) * fps + 1e-6).floor() as usize,
            None => self
                .ticks
                .partition_point(|&p| (p - self.origin) as f64 * self.tick <= t + 1e-9)
                .saturating_sub(1),
        };
        index.min(last)
    }

    /// Starts ffmpeg so the first frame out is `index` (or earlier, by `backoff` seconds).
    fn spawn(&self, index: usize, backoff: f64) -> Result<Stream> {
        let (width, height) = self.size;
        // Accurate seek drops frames before `-ss`; halfway between frames is immune to rounding.
        let seek = match index {
            0 => 0.0,
            _ => ((self.time(index - 1) + self.time(index)) / 2.0 - backoff).max(0.0),
        };
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-v", "error", "-nostdin", "-copyts"]);
        if seek > 0.0 {
            cmd.args(["-ss", &format!("{seek:.6}")]);
        }
        cmd.arg("-i")
            .arg(&self.path)
            .args(["-map", "0:v:0", "-vf", &format!("scale={width}:{height}")])
            .args(["-fps_mode", "passthrough", "-enc_time_base:v", "demux"])
            .args(["-stats_enc_pre", "pipe:2", "-stats_enc_pre_fmt"])
            .arg(format!("{PTS_LINE}{{pts}}"))
            .args(["-f", "rawvideo", "-pix_fmt", "bgra", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().context("spawning ffmpeg")?;
        let mut stdout = child.stdout.take().context("ffmpeg stdout")?;
        let stderr = child.stderr.take().context("ffmpeg stderr")?;
        let (tx, pts) = mpsc::channel();
        let name = self.path.display().to_string();
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                match line.strip_prefix(PTS_LINE).and_then(|p| p.parse().ok()) {
                    Some(pts) => {
                        let _ = tx.send(pts);
                    }
                    None => eprintln!("ffmpeg ({name}): {line}"),
                }
            }
        });
        // Two frames ahead: one waits here, one in the thread.
        let (tx, frames) = mpsc::sync_channel(1);
        thread::spawn(move || {
            // Ends with the video or with the `Stream`, which kills ffmpeg and stops receiving.
            for pts in pts {
                let mut bgra = vec![0; width as usize * height as usize * 4];
                if stdout.read_exact(&mut bgra).is_err() {
                    break;
                }
                let Ok(frame) = ImageFrame::from_bgra(width, height, bgra, Default::default())
                else {
                    break;
                };
                let image = Arc::new(RenderImage::from_frames([frame]));
                if tx.send((pts, image)).is_err() {
                    break;
                }
            }
        });
        Ok(Stream {
            child,
            frames,
            seek,
            start: index,
            last: None,
            ended: false,
        })
    }

    /// Reads frames until one at or past `target`, or the end. Returns the last frame read.
    fn read_until(&mut self, target: usize) -> Result<Option<(usize, Arc<RenderImage>)>> {
        let stream = self.stream.as_mut().context("no ffmpeg stream")?;
        while !stream.ended && stream.last.as_ref().is_none_or(|(i, _)| *i < target) {
            let Ok((pts, frame)) = stream.frames.recv() else {
                // The end, unless ffmpeg died.
                let status = stream.child.wait().context("waiting for ffmpeg")?;
                if !status.success() {
                    bail!("ffmpeg failed decoding {}: {status}", self.path.display());
                }
                stream.ended = true;
                break;
            };
            let index = self.ticks.partition_point(|&t| t <= pts).saturating_sub(1);
            stream.last = Some((index, frame));
        }
        Ok(stream.last.clone())
    }
}
