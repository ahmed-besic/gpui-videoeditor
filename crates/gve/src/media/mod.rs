//! Media engine: probing, frame-accurate video decoding, the audio mixer, muxing and output
//! encoder args. Everything goes through `ffmpeg`/`ffprobe` subprocesses; nothing links ffmpeg.
//!
//! Media time 0 is the file's start (ffprobe's format `start_time`), for video and audio alike.
//!
//! Wiring: the bridge's `Assets` keeps a `VideoDecoder` per clip and paints `frame_at(time)`;
//! `render.rs` collects each frame's `AudioEvent`s with `collect_audio`, `mix`es them to a WAV and
//! `encode_audio`s it while the frames render, then `mux`es it in after the video.
//! `Format::encoder_args` gives the ffmpeg command for each `--format` except mp4, which
//! render.rs encodes itself (quality presets, AVX2 YUV).

mod audio;
mod video;

#[cfg(test)]
mod tests;

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, de::DeserializeOwned};

pub use audio::{AudioEvent, Loudness, MIX_FORMAT, collect_audio, loudness, mix, mix_samples};
pub use video::VideoDecoder;

#[derive(Clone, Debug, PartialEq)]
pub struct MediaInfo {
    /// Seconds; `None` for stills (images) and raw streams.
    pub duration: Option<f64>,
    pub video: Option<VideoInfo>,
    pub audio: Option<AudioInfo>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoInfo {
    /// Display size: coded size with `rotation` applied.
    pub width: u32,
    pub height: u32,
    /// Average frame rate.
    pub fps: f64,
    /// Clockwise degrees the player rotates the coded frame by: 0, 90, 180 or 270.
    pub rotation: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AudioInfo {
    pub sample_rate: u32,
    pub channels: u32,
}

pub fn probe(path: &Path) -> Result<MediaInfo> {
    #[derive(Deserialize)]
    struct Probe {
        #[serde(default)]
        streams: Vec<Stream>,
        format: Format,
    }
    #[derive(Deserialize)]
    struct Format {
        duration: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(tag = "codec_type", rename_all = "lowercase")]
    enum Stream {
        Video {
            width: u32,
            height: u32,
            avg_frame_rate: String,
            r_frame_rate: String,
            #[serde(default)]
            side_data_list: Vec<SideData>,
        },
        Audio {
            sample_rate: String,
            channels: u32,
        },
        #[serde(other)]
        Other,
    }
    #[derive(Deserialize)]
    struct SideData {
        rotation: Option<f64>,
    }

    let probe: Probe = ffprobe(path, &["-show_format", "-show_streams"])?;
    let mut info = MediaInfo {
        duration: probe
            .format
            .duration
            .map(|d| d.parse())
            .transpose()
            .context("ffprobe duration")?,
        video: None,
        audio: None,
    };
    for stream in probe.streams {
        match stream {
            Stream::Video {
                width,
                height,
                avg_frame_rate,
                r_frame_rate,
                side_data_list,
            } if info.video.is_none() => {
                // ffprobe reports the display matrix angle counter-clockwise.
                let ccw = side_data_list
                    .iter()
                    .find_map(|s| s.rotation)
                    .unwrap_or(0.0);
                let rotation = ((-ccw).round() as i64).rem_euclid(360) as u32;
                let (width, height) = match rotation {
                    90 | 270 => (height, width),
                    _ => (width, height),
                };
                let fps = rational(&avg_frame_rate)
                    .or_else(|| rational(&r_frame_rate))
                    .context("ffprobe frame rate")?;
                info.video = Some(VideoInfo {
                    width,
                    height,
                    fps,
                    rotation,
                });
            }
            Stream::Audio {
                sample_rate,
                channels,
            } if info.audio.is_none() => {
                let sample_rate = sample_rate.parse().context("ffprobe sample rate")?;
                info.audio = Some(AudioInfo {
                    sample_rate,
                    channels,
                });
            }
            _ => {}
        }
    }
    Ok(info)
}

/// Runs `ffprobe -of json <args> <path>` and parses its output.
fn ffprobe<T: DeserializeOwned>(path: &Path, args: &[&str]) -> Result<T> {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-of", "json"])
        .args(args)
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .context("running ffprobe")?;
    if !output.status.success() {
        bail!(
            "ffprobe {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    serde_json::from_slice(&output.stdout)
        .with_context(|| format!("parsing ffprobe output for {}", path.display()))
}

/// `"30000/1001"` → 29.97…; `None` for `"0/0"`.
fn rational(s: &str) -> Option<f64> {
    let (n, d) = s.split_once('/')?;
    let r = n.parse::<f64>().ok()? / d.parse::<f64>().ok()?;
    (r.is_finite() && r > 0.0).then_some(r)
}

/// The ffmpeg audio codec args for an output container, by extension: `.mp4`/`.m4v` AAC 192k,
/// `.mov` 24-bit PCM, `.webm` Opus 192k. `None` if GVE can't add audio to it.
pub fn audio_codec(out: &Path) -> Option<&'static [&'static str]> {
    let ext = out.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "mp4" | "m4v" => &["-c:a", "aac", "-b:a", "192k"],
        "mov" => &["-c:a", "pcm_s24le"],
        "webm" => &["-c:a", "libopus", "-b:a", "192k"],
        _ => return None,
    })
}

/// Encodes `wav` into the audio-only file `out`, with the codec for `out`'s container (see
/// `audio_codec`), ready for `mux`.
pub fn encode_audio(wav: &Path, out: &Path) -> Result<()> {
    let Some(codec) = audio_codec(out) else {
        bail!(
            "can't add audio to '{}': expected .mp4, .mov or .webm",
            out.display()
        );
    };
    let status = Command::new("ffmpeg")
        .args(["-y", "-v", "error", "-nostdin", "-i"])
        .arg(wav)
        .args(codec)
        .arg(out)
        .status()
        .context("spawning ffmpeg")?;
    if !status.success() {
        bail!("ffmpeg audio encode failed: {status}");
    }
    Ok(())
}

/// Muxes `video` with `audio` from `encode_audio`, both stream-copied, into `out` (the same
/// container as `audio`). Writes a sibling temp file and renames it over `out` on success.
pub fn mux(video: &Path, audio: &Path, out: &Path) -> Result<()> {
    let ext = out.extension().and_then(|e| e.to_str()).unwrap_or("");
    let name = out
        .file_stem()
        .context("output file name")?
        .to_string_lossy();
    // Not render.rs's temp name: the video being muxed may be that file.
    let temp = out.with_file_name(format!(".{name}.{}.gve-mux.{ext}", std::process::id()));
    let mut cmd = Command::new("ffmpeg");
    // `-copyts` keeps the audio's negative start (Opus pre-skip), as encoding in this mux would.
    cmd.args(["-y", "-v", "error", "-nostdin", "-copyts", "-i"])
        .arg(video)
        .arg("-i")
        .arg(audio)
        .args(["-map", "0:v:0", "-map", "1:a:0", "-c", "copy"]);
    if ["mp4", "m4v"].iter().any(|e| ext.eq_ignore_ascii_case(e)) {
        cmd.args(["-movflags", "+faststart"]);
    }
    let status = cmd.arg(&temp).status().context("spawning ffmpeg")?;
    let result = if status.success() {
        fs::rename(&temp, out).with_context(|| format!("renaming to {}", out.display()))
    } else {
        Err(anyhow::anyhow!("ffmpeg mux failed: {status}"))
    };
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Output formats (`--format`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// H.264 yuv420p. Never has alpha.
    Mp4,
    /// ProRes 4444 `.mov`, 10-bit, alpha when the input has it.
    MovProres4444,
    /// VP9 `.webm`, alpha when the input has it.
    WebmVp9Alpha,
    /// Numbered PNGs; the output path is a pattern like `frames/%05d.png`.
    PngSeq,
    /// Per-frame palettes (streams without buffering the whole clip); 1-bit transparency.
    Gif,
}

impl Format {
    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "mp4" => Self::Mp4,
            "mov-prores4444" => Self::MovProres4444,
            "webm-vp9-alpha" => Self::WebmVp9Alpha,
            "png-seq" => Self::PngSeq,
            "gif" => Self::Gif,
            _ => bail!(
                "invalid format '{s}': expected mp4, mov-prores4444, webm-vp9-alpha, png-seq or gif"
            ),
        })
    }

    /// The ffmpeg arguments that read raw straight-alpha BGRA frames from stdin and encode them;
    /// append the output path. `alpha` says whether the frames carry real transparency.
    /// YUV outputs are BT.709 limited range and tagged so (untagged HD plays as BT.709 anyway).
    pub fn encoder_args(self, width: u32, height: u32, fps: f64, alpha: bool) -> Vec<String> {
        // Tags via the filter: ffmpeg's -colorspace options don't reach every encoder (ProRes).
        let yuv = |pix_fmt| {
            format!(
                "scale=out_color_matrix=bt709:out_range=tv,format={pix_fmt},\
                 setparams=range=tv:colorspace=bt709:color_primaries=bt709:color_trc=bt709"
            )
        };
        let (filter, codec): (String, &[&str]) = match self {
            Self::Mp4 => {
                if width % 2 == 1 || height % 2 == 1 {
                    eprintln!(
                        "warning: H.264 needs an even size; padding {width}x{height} with black"
                    );
                }
                (
                    format!("pad=ceil(iw/2)*2:ceil(ih/2)*2,{}", yuv("yuv420p")),
                    &["-c:v", "libx264", "-preset", "superfast", "-crf", "21"],
                )
            }
            Self::MovProres4444 => (
                yuv(if alpha { "yuva444p10le" } else { "yuv444p10le" }),
                &["-c:v", "prores_ks", "-profile:v", "4444", "-vendor", "apl0"],
            ),
            // libvpx encodes alpha as a second stream; alt-ref frames break it.
            Self::WebmVp9Alpha => (
                yuv(if alpha { "yuva420p" } else { "yuv420p" }),
                &[
                    "-c:v",
                    "libvpx-vp9",
                    "-auto-alt-ref",
                    "0",
                    "-b:v",
                    "0",
                    "-crf",
                    "30",
                    "-deadline",
                    "good",
                    "-cpu-used",
                    "4",
                    "-row-mt",
                    "1",
                ],
            ),
            Self::PngSeq => (
                format!("format={}", if alpha { "rgba" } else { "rgb24" }),
                &["-c:v", "png", "-f", "image2"],
            ),
            Self::Gif => (
                format!(
                    "split[a][b];[a]palettegen=stats_mode=single:reserve_transparent={}[p];\
                     [b][p]paletteuse=new=1:alpha_threshold=128",
                    u8::from(alpha)
                ),
                &[],
            ),
        };
        let (size, fps) = (format!("{width}x{height}"), fps.to_string());
        [
            "-y", "-v", "error", "-f", "rawvideo", "-pix_fmt", "bgra", "-s", &size, "-r", &fps,
            "-i", "-", "-vf", &filter,
        ]
        .iter()
        .chain(codec)
        .map(|s| s.to_string())
        .collect()
    }
}

/// Fails unless `ffmpeg` is installed and new enough (checked once).
fn require_ffmpeg() -> Result<()> {
    static CHECK: OnceLock<Result<(), String>> = OnceLock::new();
    CHECK
        .get_or_init(|| {
            let output = Command::new("ffmpeg")
                .arg("-version")
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("GVE needs ffmpeg 6.1 or newer on PATH: {e}"))?;
            let line = String::from_utf8_lossy(&output.stdout);
            let line = line.lines().next().unwrap_or_default();
            match ffmpeg_version(line) {
                Some(version) if version < (6, 1) => Err(format!(
                    "GVE needs ffmpeg 6.1 or newer, found {}.{}",
                    version.0, version.1
                )),
                // Git builds ("N-…") are newer than any release.
                _ => Ok(()),
            }
        })
        .clone()
        .map_err(anyhow::Error::msg)
}

/// `(major, minor)` from `ffmpeg -version`'s first line; `None` for git builds.
fn ffmpeg_version(line: &str) -> Option<(u32, u32)> {
    let version = line.strip_prefix("ffmpeg version ")?;
    let version = version.strip_prefix('n').unwrap_or(version);
    let mut parts = version.split(|c: char| !c.is_ascii_digit());
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// `src` (project-relative, as in the node tree) inside `project`.
fn project_path(project: &Path, relative: &Path) -> Result<PathBuf> {
    if !relative.components().all(|c| {
        matches!(
            c,
            std::path::Component::Normal(_) | std::path::Component::CurDir
        )
    }) {
        bail!(
            "src '{}' must be a path inside the project folder",
            relative.display()
        );
    }
    Ok(project.join(relative))
}
