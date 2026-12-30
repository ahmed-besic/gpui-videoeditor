//! The audio mixer. Each frame, every audible node contributes an `AudioEvent`; events with the
//! same `key` on consecutive frames form one track, stitched sample-continuously.
//!
//! Output sample `n` belongs to frame `i` when `b(i) <= n < b(i + 1)`, with
//! `b(i) = round(i * 48000 / fps)`. Within frame `i`, sample `n` plays the source at
//! `time_i + (n / 48000 - i / fps) * rate_i`. When time advances normally
//! (`time_{i+1} = time_i + rate / fps`) this is one continuous line across frames, so there are
//! no seams. Positions between source samples are linearly interpolated (rate ≠ 1 changes pitch,
//! like a tape). Gain ramps linearly from frame `i`'s volume to frame `i + 1`'s across the
//! slice. Where a run of frames starts, the gain fades in over 5 ms; after its last frame, the
//! source plays on for 5 ms more, fading out at that frame's volume. Cuts and gaps don't click.
//!
//! Each source is decoded once, only over the time range its events use (plus pre-roll).
//!
//! Keys are summed. If the sum peaks above 1.0, every sample above 0.8 is soft-clipped with a
//! tanh knee towards 1.0 (and a warning is printed); mixes that fit are untouched.

use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io::{self, BufWriter, ErrorKind, Read, Write as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context as _, Result, bail};

use serde::{Deserialize, de::IgnoredAny};

use super::{AudioInfo, ffprobe, project_path};
use crate::tree::{Element, Kind, Node};

const SAMPLE_RATE: u32 = 48_000;
const SR: f64 = SAMPLE_RATE as f64;
/// What `mix` writes.
pub const MIX_FORMAT: AudioInfo = AudioInfo {
    sample_rate: SAMPLE_RATE,
    channels: 2,
};
/// Fade length where a track starts and after it stops: 5 ms.
const FADE: usize = 240;
/// Seek points sit on this grid (seconds): whole samples at every common rate (8–96 kHz, the
/// 44.1 kHz family included), so a decoded range lines up exactly with a decode from the start.
const SEEK_GRID: f64 = 0.04;
/// Decoded before a range's first use, for codec pre-roll after a seek (AAC, MP3).
const PREROLL: f64 = 0.5;
/// The soft clipper leaves samples below this untouched.
const KNEE: f32 = 0.8;

/// One audible node in one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioEvent {
    pub frame: u32,
    /// Stable across frames for the same track.
    pub key: String,
    pub src: PathBuf,
    /// Seconds into the media file at the start of the frame.
    pub time: f64,
    pub rate: f64,
    /// Linear gain, 0 to 1.
    pub volume: f64,
}

/// Appends `tree`'s audible nodes at `frame`: every `audio` node and every unmuted `video` node.
/// `src` paths resolve inside `project`.
pub fn collect_audio(
    tree: &Node,
    frame: u32,
    project: &Path,
    out: &mut Vec<AudioEvent>,
) -> Result<()> {
    fn walk(node: &Node, frame: u32, out: &mut Vec<AudioEvent>) {
        let Node::Element(Element { kind, children, .. }) = node else {
            return;
        };
        if let Kind::Audio {
            src,
            time,
            rate,
            volume,
            key,
        }
        | Kind::Video {
            src,
            time,
            rate,
            volume,
            key,
            muted: false,
        } = kind
        {
            out.push(AudioEvent {
                frame,
                key: key.clone(),
                src: src.into(),
                time: *time,
                rate: *rate,
                volume: *volume,
            });
        }
        for child in children {
            walk(child, frame, out);
        }
    }

    let first = out.len();
    walk(tree, frame, out);
    for event in &mut out[first..] {
        event.src = project_path(project, &event.src)?;
    }
    Ok(())
}

/// Mixes `events` (frames at `fps`) into a `duration`-second 48 kHz stereo 32-bit float WAV.
/// Returns how many dB the mix went over full scale before soft clipping; 0 if it fits.
pub fn mix(events: &[AudioEvent], fps: f64, duration: f64, wav: &Path) -> Result<f64> {
    let (samples, over) = mix_samples(events, fps, duration)?;
    write_wav(wav, &samples).with_context(|| format!("writing {}", wav.display()))?;
    Ok(over)
}

/// The mix as interleaved stereo samples, and its dB over full scale (see `mix`).
pub fn mix_samples(events: &[AudioEvent], fps: f64, duration: f64) -> Result<(Vec<f32>, f64)> {
    let total = (duration * SR).round() as usize;
    let boundary = |frame: u32| (f64::from(frame) * SR / fps).round() as usize;
    let mut tracks: BTreeMap<&str, BTreeMap<u32, &AudioEvent>> = BTreeMap::new();
    for event in events {
        if tracks
            .entry(&event.key)
            .or_default()
            .insert(event.frame, event)
            .is_some()
        {
            bail!(
                "two audio nodes share the key '{}' at frame {}; give each a distinct `key`",
                event.key,
                event.frame
            );
        }
    }

    // Each source's time range: every slice, plus the fade-out tail.
    let span = 1.0 / fps + FADE as f64 / SR;
    let mut ranges: BTreeMap<&Path, (f64, f64)> = BTreeMap::new();
    for event in events {
        let (a, b) = (event.time, event.time + event.rate * span);
        let range = ranges
            .entry(&event.src)
            .or_insert((f64::INFINITY, f64::NEG_INFINITY));
        *range = (range.0.min(a.min(b)), range.1.max(a.max(b)));
    }
    let sources = ranges
        .into_iter()
        .map(|(path, (from, to))| Ok((path, decode(path, from, to)?)))
        .collect::<Result<HashMap<_, _>>>()?;

    let mut out = vec![0f32; total * 2];
    for track in tracks.values() {
        for (&frame, event) in track {
            let starts_run = frame == 0 || !track.contains_key(&(frame - 1));
            let next = track.get(&(frame + 1));
            let next_volume = next.map_or(event.volume, |e| e.volume);
            if event.volume == 0.0 && next_volume == 0.0 {
                continue;
            }
            let (start, end) = (boundary(frame), boundary(frame + 1));
            let stop = if next.is_some() { end } else { end + FADE };
            let source = &sources[event.src.as_path()];
            let frame_start = f64::from(frame) / fps;
            for n in start..stop.min(total) {
                let mut gain = if n < end {
                    let ramp = (n - start) as f64 / (end - start) as f64;
                    event.volume + (next_volume - event.volume) * ramp
                } else {
                    event.volume * (1.0 - (n - end) as f64 / FADE as f64)
                };
                if starts_run && n - start < FADE {
                    gain *= (n - start) as f64 / FADE as f64;
                }
                let position = (event.time + (n as f64 / SR - frame_start) * event.rate) * SR;
                let [left, right] = source.sample_at(position);
                out[2 * n] += left * gain as f32;
                out[2 * n + 1] += right * gain as f32;
            }
        }
    }
    let over = soft_clip(&mut out);
    Ok((out, over))
}

/// A decoded stretch of a source: 48 kHz interleaved stereo from sample `start` of the file.
pub(super) struct Clip {
    start: usize,
    pub(super) samples: Vec<f32>,
}

impl Clip {
    /// The stereo sample at fractional file `position`, linearly interpolated; silence outside.
    fn sample_at(&self, position: f64) -> [f32; 2] {
        let at = |i: f64| {
            let i = i - self.start as f64;
            if i < 0.0 || i >= (self.samples.len() / 2) as f64 {
                return [0.0; 2];
            }
            let i = i as usize * 2;
            [self.samples[i], self.samples[i + 1]]
        };
        let floor = position.floor();
        let fraction = (position - floor) as f32;
        let ([l0, r0], [l1, r1]) = (at(floor), at(floor + 1.0));
        [l0 + (l1 - l0) * fraction, r0 + (r1 - r0) * fraction]
    }
}

fn soft_clip(samples: &mut [f32]) -> f64 {
    let peak = samples.iter().fold(0f32, |peak, s| peak.max(s.abs()));
    if peak <= 1.0 {
        return 0.0;
    }
    let over = 20.0 * f64::from(peak).log10();
    eprintln!(
        "warning: the audio mix peaks at {over:+.1} dBFS; soft-clipping samples above {KNEE}"
    );
    for sample in samples {
        let level = sample.abs();
        if level > KNEE {
            let over = (level - KNEE) / (1.0 - KNEE);
            *sample = sample.signum() * (KNEE + (1.0 - KNEE) * over.tanh());
        }
    }
    over
}

/// How a file's first audio stream sounds, in numbers.
pub struct Loudness {
    /// Integrated LUFS; `None` for silence, or under the 0.4 s it takes to measure.
    pub integrated: Option<f64>,
    /// dBTP; `None` for silence.
    pub true_peak: Option<f64>,
    /// Start and end, in seconds, of every 2 s or more below -60 dBFS.
    pub silent: Vec<(f64, f64)>,
}

impl Loudness {
    /// One line for the levels, one for the silences.
    pub fn human(&self) -> String {
        let loudness = match self.integrated {
            Some(lufs) => format!("{lufs:.1} LUFS"),
            None => "none (silent, or under 0.4 s)".into(),
        };
        let peak = match self.true_peak {
            Some(peak) => format!("{peak:.1} dBTP"),
            None => "none (silent)".into(),
        };
        let silent = match self.silent.as_slice() {
            [] => "no silence of 2 s or more".into(),
            silent => {
                let stretches: Vec<_> = silent
                    .iter()
                    .map(|(start, end)| format!("{start:.2}s to {end:.2}s"))
                    .collect();
                format!("silent from {}", stretches.join(", "))
            }
        };
        format!("  loudness {loudness}, true peak {peak}\n  {silent}\n")
    }
}

/// Measures `path`'s first audio stream over the file's `duration` with ffmpeg's filters, which
/// log their results. Where the stream has no samples (it starts late, stops early), it's silent.
pub fn loudness(path: &Path, duration: Option<f64>) -> Result<Loudness> {
    let pad = duration.map_or(String::new(), |d| format!("apad=whole_dur={d},"));
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostats", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-af"])
        .arg(format!(
            "aresample=async=1:first_pts=0,{pad}\
             ebur128=peak=true:framelog=verbose,silencedetect=noise=-60dB:duration=2"
        ))
        .args(["-f", "null", "-"])
        .output()
        .context("spawning ffmpeg")?;
    let log = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        bail!(
            "ffmpeg failed measuring the audio of {}: {}",
            path.display(),
            log.lines().last().unwrap_or_default()
        );
    }
    let number = |text: &str| text.split_whitespace().next()?.parse::<f64>().ok();
    let summary = |label: &str| {
        log.lines()
            .find_map(|line| number(line.trim().strip_prefix(label)?))
            .with_context(|| format!("no '{label}' in ffmpeg's ebur128 summary"))
    };
    let times = |label: &'static str| {
        log.lines()
            .filter_map(move |line| number(line.split_once(label)?.1))
    };
    Ok(Loudness {
        // -70 is where ebur128 starts: nothing was loud or long enough to count.
        integrated: Some(summary("I:")?).filter(|lufs| *lufs > -70.0),
        true_peak: Some(summary("Peak:")?).filter(|peak| peak.is_finite()),
        silent: times("] silence_start: ")
            .map(|start| start.max(0.0))
            .zip(times("] silence_end: "))
            .collect(),
    })
}

/// The first audio stream between `from` and `to` seconds as 48 kHz stereo f32, on the file's
/// timeline (silence is padded when the audio starts after the file). Empty when there's no
/// audio stream: stills and silent clips.
pub(super) fn decode(path: &Path, from: f64, to: f64) -> Result<Clip> {
    #[derive(Deserialize)]
    struct Probe {
        #[serde(default)]
        streams: Vec<IgnoredAny>,
    }
    // ffmpeg refuses an output without streams, so ask first.
    let probe: Probe = ffprobe(
        path,
        &["-select_streams", "a:0", "-show_entries", "stream=index"],
    )?;
    if probe.streams.is_empty() {
        return Ok(Clip {
            start: 0,
            samples: Vec::new(),
        });
    }
    let seek = ((from - PREROLL) / SEEK_GRID).floor().max(0.0) * SEEK_GRID;
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-v", "error", "-nostdin"]);
    if seek > 0.0 {
        cmd.args(["-ss", &format!("{seek:.6}")]);
    }
    if to.is_finite() {
        cmd.args(["-t", &format!("{:.6}", to + PREROLL - seek)]);
    }
    let mut child = cmd
        .arg("-i")
        .arg(path)
        .args(["-map", "0:a:0", "-af", "aresample=48000:first_pts=0"])
        .args(["-ac", "2", "-f", "f32le", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .context("spawning ffmpeg")?;
    let samples = read_f32(child.stdout.take().context("ffmpeg stdout")?)
        .with_context(|| format!("decoding audio from {}", path.display()))?;
    let status = child.wait().context("waiting for ffmpeg")?;
    if !status.success() {
        bail!(
            "ffmpeg failed decoding audio from {}: {status}",
            path.display()
        );
    }
    Ok(Clip {
        start: (seek * SR).round() as usize,
        samples,
    })
}

/// Little-endian f32s, converted as they stream in (no second copy of the bytes).
fn read_f32(mut reader: impl Read) -> io::Result<Vec<f32>> {
    let mut samples = Vec::new();
    let mut buf = [0u8; 1 << 16];
    let mut filled = 0;
    loop {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => return Ok(samples),
            Ok(n) => filled += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
        let whole = filled - filled % 4;
        samples.extend(
            buf[..whole]
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        );
        buf.copy_within(whole..filled, 0);
        filled -= whole;
    }
}

fn write_wav(path: &Path, samples: &[f32]) -> std::io::Result<()> {
    let data_len = u32::try_from(samples.len() * 4).map_err(std::io::Error::other)?;
    let mut w = BufWriter::new(File::create(path)?);
    w.write_all(b"RIFF")?;
    w.write_all(&(36 + data_len).to_le_bytes())?;
    w.write_all(b"WAVEfmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&3u16.to_le_bytes())?; // IEEE float
    w.write_all(&2u16.to_le_bytes())?; // channels
    w.write_all(&SAMPLE_RATE.to_le_bytes())?;
    w.write_all(&(SAMPLE_RATE * 8).to_le_bytes())?; // bytes per second
    w.write_all(&8u16.to_le_bytes())?; // block align
    w.write_all(&32u16.to_le_bytes())?; // bits per sample
    w.write_all(b"data")?;
    w.write_all(&data_len.to_le_bytes())?;
    for sample in samples {
        w.write_all(&sample.to_le_bytes())?;
    }
    w.flush()
}
