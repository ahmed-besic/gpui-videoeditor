//! Fixtures are generated with ffmpeg into a temp dir per test and deleted afterwards.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

use gpui::{DevicePixels, RenderImage, size};

use super::{audio::*, *};
use crate::tree::Node;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("gve-media-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn ffmpeg(args: &[&str]) {
    let output = Command::new("ffmpeg")
        .args(["-y", "-v", "error", "-nostdin"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "ffmpeg {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn ffprobe_json(path: &Path) -> serde_json::Value {
    ffprobe(path, &["-show_format", "-show_streams"]).unwrap()
}

/// 64x48 frames, each a solid color that encodes its index (see `index_of`).
const INDEX_COLORS: &str = "format=rgb24,geq=r='16*mod(N,16)':g='16*floor(N/16)':b=128";

fn index_clip(out: &Path, rate: &str, frames: usize, codec: &[&str]) {
    let source = format!("color=black:s=64x48:r={rate},{INDEX_COLORS}");
    let frames = frames.to_string();
    let mut args = vec!["-f", "lavfi", "-i", &source, "-frames:v", &frames];
    args.extend(codec);
    args.push(out.to_str().unwrap());
    ffmpeg(&args);
}

const H264: &[&str] = &["-c:v", "libx264", "-crf", "0", "-g", "12", "-bf", "2"];

/// The index encoded in a frame's center pixel.
fn index_of(frame: &RenderImage) -> usize {
    let (size, bgra) = (frame.size(0), frame.as_bytes(0).unwrap());
    let i = ((size.height.0 / 2 * size.width.0 + size.width.0 / 2) * 4) as usize;
    let [_, g, r] = [bgra[i], bgra[i + 1], bgra[i + 2]];
    let step = |c: u8| (f64::from(c) / 16.0).round() as usize;
    step(r) + 16 * step(g)
}

#[test]
fn frame_at_returns_the_source_frame_for_forward_backward_held_and_past_end_times() {
    let dir = TempDir::new("frame-at");
    let vp9 = &["-c:v", "libvpx-vp9", "-lossless", "1", "-g", "12"][..];
    let clips = [
        ("30.mp4", "30", 30.0, H264),
        ("2997.mp4", "30000/1001", 30000.0 / 1001.0, H264),
        // Millisecond timestamps that don't sit exactly on frame boundaries.
        ("2997.webm", "30000/1001", 30000.0 / 1001.0, vp9),
        // MPEG-TS starts at 1.4 s.
        ("30.ts", "30", 30.0, H264),
    ];
    // In source frames: forward, held, fractional, small skip, big jump, backward, past the end.
    let script = [
        0.0, 1.0, 2.0, 2.0, 3.5, 10.999, 14.0, 90.0, 30.0, 31.0, 149.0, 1000.0, -5.0, 0.0,
    ];
    for (name, rate, fps, codec) in clips {
        let path = dir.join(name);
        index_clip(&path, rate, 150, codec);
        let mut decoder = VideoDecoder::open(&path, (32, 24)).unwrap();
        let mut previous: Option<Arc<RenderImage>> = None;
        for at in script {
            let frame = decoder.frame_at(at / fps).unwrap();
            let expected = (at + 1e-6).floor().clamp(0.0, 149.0) as usize;
            assert_eq!(index_of(&frame), expected, "{name} at frame {at}");
            assert_eq!(frame.size(0), size(DevicePixels(32), DevicePixels(24)));
            if let Some(previous) = &previous
                && index_of(previous) == expected
            {
                assert!(
                    Arc::ptr_eq(previous, &frame),
                    "{name}: held frame re-decoded"
                );
            }
            previous = Some(frame);
        }
    }
}

#[test]
fn frame_at_on_vfr_shows_the_frame_whose_pts_covers_t() {
    let dir = TempDir::new("vfr");
    let path = dir.join("vfr.mp4");
    // Frames 0-9 every 1/30 s from 0, then a 0.5 s gap: frame 10 at 0.833 s, 12 at 0.9 s.
    let source = format!(
        "color=black:s=64x48:r=30,{INDEX_COLORS},settb=1/1000,setpts='N*1000/30+gte(N,10)*500'"
    );
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        &source,
        "-frames:v",
        "20",
        "-fps_mode",
        "passthrough",
        // Keep settb's 1 ms time base. `demux` is what the decoder uses too (ffmpeg 7+);
        // ffmpeg 9 dropped the older `-1` spelling.
        "-enc_time_base",
        "demux",
        "-c:v",
        "libx264",
        "-crf",
        "0",
        path.to_str().unwrap(),
    ]);
    let mut decoder = VideoDecoder::open(&path, (64, 48)).unwrap();
    for (t, expected) in [(0.32, 9), (0.8, 9), (0.84, 10), (0.9, 12), (0.1, 3)] {
        assert_eq!(index_of(&decoder.frame_at(t).unwrap()), expected, "t = {t}");
    }
}

#[test]
fn probe_reports_duration_streams_and_display_size() {
    let dir = TempDir::new("probe");
    let (plain, rotated, still) = (
        dir.join("av.mp4"),
        dir.join("rotated.mp4"),
        dir.join("still.png"),
    );
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc2=s=64x48:r=30000/1001:d=2",
        "-f",
        "lavfi",
        "-i",
        "sine=r=44100:d=2",
        "-c:v",
        "libx264",
        "-c:a",
        "aac",
        plain.to_str().unwrap(),
    ]);
    ffmpeg(&[
        "-display_rotation",
        "90",
        "-i",
        plain.to_str().unwrap(),
        "-c",
        "copy",
        rotated.to_str().unwrap(),
    ]);
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "color=red:s=64x48",
        "-frames:v",
        "1",
        still.to_str().unwrap(),
    ]);
    let ntsc = 30000.0 / 1001.0;
    let mono = Some(AudioInfo {
        sample_rate: 44100,
        channels: 1,
    });
    for (path, duration, (width, height, rotation, fps), audio) in [
        (plain, Some(2.0), (64, 48, 0, ntsc), mono.clone()),
        (rotated, Some(2.0), (48, 64, 270, ntsc), mono),
        // Images have no duration.
        (still, None, (64, 48, 0, 25.0), None),
    ] {
        let info = probe(&path).unwrap();
        match (info.duration, duration) {
            (Some(actual), Some(expected)) => assert!((actual - expected).abs() < 0.05, "{actual}"),
            (actual, expected) => assert_eq!(actual, expected),
        }
        let video = info.video.unwrap();
        assert_eq!(
            (video.width, video.height, video.rotation),
            (width, height, rotation)
        );
        assert!((video.fps - fps).abs() < 1e-9, "{}", video.fps);
        assert_eq!(info.audio, audio);
    }
}

#[test]
fn decoder_honors_rotation_metadata() {
    let dir = TempDir::new("rotation");
    let (plain, rotated) = (dir.join("plain.mp4"), dir.join("rotated.mp4"));
    // Left half red, right half blue.
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "color=black:s=64x48:d=1,format=rgb24,geq=r='255*lt(X,W/2)':g=0:b='255*gte(X,W/2)'",
        "-c:v",
        "libx264",
        "-crf",
        "0",
        plain.to_str().unwrap(),
    ]);
    ffmpeg(&[
        "-display_rotation",
        "90",
        "-i",
        plain.to_str().unwrap(),
        "-c",
        "copy",
        rotated.to_str().unwrap(),
    ]);
    let frame = VideoDecoder::open(&rotated, (48, 64))
        .unwrap()
        .frame_at(0.0)
        .unwrap();
    let bgra = frame.as_bytes(0).unwrap();
    let pixel = |x: usize, y: usize| {
        let i = (y * 48 + x) * 4;
        (bgra[i + 2] > 128, bgra[i] > 128) // (red, blue)
    };
    // 90° counter-clockwise: the left half ends up at the bottom.
    assert_eq!(
        [pixel(24, 4), pixel(24, 60)],
        [(false, true), (true, false)]
    );
}

fn event(key: &str, src: &Path, frame: u32, time: f64, rate: f64, volume: f64) -> AudioEvent {
    AudioEvent {
        frame,
        key: key.into(),
        src: src.into(),
        time,
        rate,
        volume,
    }
}

#[test]
fn mix_matches_the_continuously_decoded_source() {
    let dir = TempDir::new("mix");
    let path = |name| dir.join(name);
    let (tone, tone2, aac, dc, still) = (
        path("tone.wav"),
        path("tone2.wav"),
        path("tone.m4a"),
        path("dc.wav"),
        path("still.png"),
    );
    // Left 440 Hz, right 660 Hz; a 1 kHz mono tone; 44.1 kHz AAC; constant 0.5; an image.
    let stereo = "sine=f=440:r=48000:d=4[l];sine=f=660:r=48000:d=4[r];[l][r]amerge";
    ffmpeg(&[
        "-filter_complex",
        stereo,
        "-c:a",
        "pcm_f32le",
        tone.to_str().unwrap(),
    ]);
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "sine=f=1000:r=48000:d=4",
        "-c:a",
        "pcm_f32le",
        tone2.to_str().unwrap(),
    ]);
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "sine=f=440:r=44100:d=4",
        "-c:a",
        "aac",
        aac.to_str().unwrap(),
    ]);
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "aevalsrc=0.5|0.5:s=48000:d=4",
        "-c:a",
        "pcm_f32le",
        dc.to_str().unwrap(),
    ]);
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "color=red:s=8x8",
        "-frames:v",
        "1",
        still.to_str().unwrap(),
    ]);
    let whole = |path: &Path| decode(path, 0.0, f64::INFINITY).unwrap().samples;
    let (a, b, c) = (whole(&tone), whole(&tone2), whole(&aac));
    let at = |source: &[f32], n: usize| [source[2 * n], source[2 * n + 1]];
    // Tracks fade in over 240 samples (5 ms) where they start.
    let fade_in = |[l, r]: [f32; 2], k: usize| {
        let gain = (k as f32 / 240.0).min(1.0);
        [l * gain, r * gain]
    };
    let constant = |frames: std::ops::Range<u32>, volume: fn(u32) -> f64| -> Vec<AudioEvent> {
        frames
            .map(|i| event("dc", &dc, i, f64::from(i) / 30.0, 1.0, volume(i)))
            .collect()
    };

    let ntsc = 30000.0 / 1001.0;
    type Expected<'a> = Box<dyn Fn(usize) -> [f32; 2] + 'a>;
    let cases: [(&str, f64, f64, Vec<AudioEvent>, Expected); 8] = [
        (
            "one key stitched across 29.97 fps frames, trimmed by 0.25 s",
            ntsc,
            2.0,
            (0..61)
                .map(|i| event("a", &tone, i, 0.25 + f64::from(i) / ntsc, 1.0, 1.0))
                .collect(),
            Box::new(|n| fade_in(at(&a, n + 12_000), n)),
        ),
        (
            "rate 2",
            30.0,
            1.5,
            (0..45)
                .map(|i| event("a", &tone, i, 2.0 * f64::from(i) / 30.0, 2.0, 1.0))
                .collect(),
            Box::new(|n| fade_in(at(&a, 2 * n), n)),
        ),
        (
            "two keys sum",
            30.0,
            1.0,
            (0..30)
                .flat_map(|i| {
                    let t = f64::from(i) / 30.0;
                    [
                        event("a", &tone, i, t, 1.0, 1.0),
                        event("b", &tone2, i, t, 1.0, 1.0),
                    ]
                })
                .collect(),
            Box::new(|n| {
                fade_in(
                    [at(&a, n)[0] + at(&b, n)[0], at(&a, n)[1] + at(&b, n)[1]],
                    n,
                )
            }),
        ),
        (
            "a key starting at 1.5 s",
            30.0,
            2.5,
            (45..75)
                .map(|i| event("a", &tone, i, f64::from(i - 45) / 30.0, 1.0, 1.0))
                .collect(),
            Box::new(|n| {
                if n < 72_000 {
                    [0.0; 2]
                } else {
                    fade_in(at(&a, n - 72_000), n - 72_000)
                }
            }),
        ),
        (
            "a compressed 44.1 kHz source used from 2.5 s (decoded from a seek)",
            30.0,
            1.0,
            (0..30)
                .map(|i| event("c", &aac, i, 2.5 + f64::from(i) / 30.0, 1.0, 1.0))
                .collect(),
            Box::new(|n| fade_in(at(&c, n + 120_000), n)),
        ),
        (
            "volume ramps per sample; after the last frame (44) it fades out over 5 ms",
            30.0,
            2.0,
            constant(0..45, |i| f64::from(i) / 60.0),
            Box::new(|n| {
                let gain = match n {
                    ..72_000 => {
                        (n as f64 / 96_000.0).min(44.0 / 60.0) * (n as f64 / 240.0).min(1.0)
                    }
                    72_000..72_240 => 44.0 / 60.0 * (1.0 - (n - 72_000) as f64 / 240.0),
                    _ => 0.0,
                };
                [0.5 * gain as f32; 2]
            }),
        ),
        (
            "a gap fades out and back in",
            30.0,
            2.0,
            [constant(0..30, |_| 1.0), constant(40..60, |_| 1.0)].concat(),
            Box::new(|n| {
                let gain = match n {
                    ..48_000 => (n as f64 / 240.0).min(1.0),
                    48_000..48_240 => 1.0 - (n - 48_000) as f64 / 240.0,
                    48_240..64_000 => 0.0,
                    _ => ((n - 64_000) as f64 / 240.0).min(1.0),
                };
                [0.5 * gain as f32; 2]
            }),
        ),
        (
            "an image is silent",
            30.0,
            1.0,
            (0..30)
                .map(|i| event("v", &still, i, f64::from(i) / 30.0, 1.0, 1.0))
                .collect(),
            Box::new(|_| [0.0; 2]),
        ),
    ];
    for (name, fps, duration, events, expected) in cases {
        let (mixed, _) = mix_samples(&events, fps, duration).unwrap();
        assert_eq!(
            mixed.len(),
            (duration * 48_000.0).round() as usize * 2,
            "{name}"
        );
        for n in 0..mixed.len() / 2 {
            let [l, r] = expected(n);
            let error = (mixed[2 * n] - l).abs().max((mixed[2 * n + 1] - r).abs());
            // Decoding after a seek (AAC) differs by float noise (~1e-5). A one-sample shift is
            // ~7e-3 here, and a per-frame gain step ~8e-3.
            assert!(error < 1e-4, "{name}: sample {n} off by {error}");
        }
    }
}

#[test]
fn collect_audio_gathers_audio_and_unmuted_video_nodes() {
    use crate::tree::{Element, Kind};
    let elem = |kind, children| Node::Element(Element::new(kind, "", children));
    let tree = elem(
        Kind::Div {},
        vec![elem(
            Kind::Sequence {
                name: "Intro".into(),
                from: 1.0,
                duration: 2.0,
                exiting: false,
            },
            vec![
                elem(
                    Kind::Video {
                        src: "clip.mp4".into(),
                        time: 0.5,
                        rate: 2.0,
                        volume: 1.0,
                        muted: false,
                        key: "/Intro@1/clip.mp4".into(),
                    },
                    Vec::new(),
                ),
                elem(
                    Kind::Video {
                        src: "clip.mp4".into(),
                        time: 0.7,
                        rate: 1.0,
                        volume: 0.5,
                        muted: false,
                        key: "/Intro@1/clip.mp4#b".into(),
                    },
                    Vec::new(),
                ),
                elem(
                    Kind::Video {
                        src: "quiet.mp4".into(),
                        time: 0.0,
                        rate: 1.0,
                        volume: 1.0,
                        muted: true,
                        key: "/Intro@1/quiet.mp4".into(),
                    },
                    Vec::new(),
                ),
                elem(
                    Kind::Audio {
                        src: "music.mp3".into(),
                        time: 1.0,
                        rate: 1.5,
                        volume: 0.3,
                        key: "/Intro@1/music.mp3".into(),
                    },
                    Vec::new(),
                ),
            ],
        )],
    );
    let project = Path::new("/project");
    let mut events = Vec::new();
    collect_audio(&tree, 7, project, &mut events).unwrap();
    assert_eq!(
        events,
        [
            event(
                "/Intro@1/clip.mp4",
                &project.join("clip.mp4"),
                7,
                0.5,
                2.0,
                1.0
            ),
            event(
                "/Intro@1/clip.mp4#b",
                &project.join("clip.mp4"),
                7,
                0.7,
                1.0,
                0.5
            ),
            event(
                "/Intro@1/music.mp3",
                &project.join("music.mp3"),
                7,
                1.0,
                1.5,
                0.3
            ),
        ]
    );

    let outside = elem(
        Kind::Audio {
            src: "../x.mp3".into(),
            time: 0.0,
            rate: 1.0,
            volume: 1.0,
            key: "k".into(),
        },
        Vec::new(),
    );
    assert!(collect_audio(&outside, 0, project, &mut events).is_err());
}

#[test]
fn mux_adds_the_mixed_audio_with_the_container_codec() {
    let dir = TempDir::new("mux");
    let (tone, wav) = (dir.join("tone.wav"), dir.join("mix.wav"));
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "sine=f=440:r=48000:d=3",
        "-c:a",
        "pcm_f32le",
        tone.to_str().unwrap(),
    ]);
    let events: Vec<_> = (0..60)
        .map(|i| event("a", &tone, i, f64::from(i) / 30.0, 1.0, 1.0))
        .collect();
    mix(&events, 30.0, 2.0, &wav).unwrap();

    let (h264, vp9) = (dir.join("video.mp4"), dir.join("video.webm"));
    for (path, codec) in [(&h264, "libx264"), (&vp9, "libvpx-vp9")] {
        ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=64x48:r=30:d=2",
            "-c:v",
            codec,
            path.to_str().unwrap(),
        ]);
    }
    for (video, out, audio_codec) in [
        (&h264, "out.mp4", "aac"),
        (&h264, "out.mov", "pcm_s24le"),
        (&vp9, "out.webm", "opus"),
    ] {
        let (out, audio) = (dir.join(out), dir.join(&format!("audio-{out}")));
        encode_audio(&wav, &audio).unwrap();
        mux(video, &audio, &out).unwrap();
        // The audio keeps its start, negative for Opus (pre-skip), when copied in.
        let first_pts = |path: &Path| {
            let args = ["-select_streams", "a", "-show_entries", "packet=pts_time"];
            let probe: serde_json::Value = ffprobe(path, &args).unwrap();
            probe["packets"][0]["pts_time"].clone()
        };
        assert_eq!(first_pts(&out), first_pts(&audio), "{}", out.display());
        let probe = ffprobe_json(&out);
        let streams: Vec<_> = probe["streams"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["codec_type"].as_str().unwrap(),
                    s["codec_name"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(streams[1], ("audio", audio_codec), "{}", out.display());
        assert_eq!(streams[0].0, "video");
        let duration: f64 = probe["format"]["duration"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!(
            (duration - 2.0).abs() < 0.05,
            "{}: {duration}",
            out.display()
        );
    }
}

#[test]
fn encoder_args_keep_alpha_colors_and_odd_sizes() {
    let dir = TempDir::new("encode");
    // Left half transparent, right half opaque (32, 192, 64).
    let frame = |width: u32, height: u32| -> Vec<u8> {
        (0..width * height)
            .flat_map(|i| {
                if i % width < width / 2 {
                    [0, 0, 0, 0]
                } else {
                    [64, 192, 32, 255]
                }
            })
            .collect()
    };
    fs::create_dir(dir.join("png")).unwrap();
    for (format, out, decoder, (width, height), left_alpha) in [
        (Format::Mp4, "a.mp4", None, (32, 32), 255),
        // H.264 needs even sizes: padded.
        (Format::Mp4, "odd.mp4", None, (33, 31), 255),
        (Format::MovProres4444, "a.mov", None, (32, 32), 0),
        (
            Format::WebmVp9Alpha,
            "a.webm",
            Some("libvpx-vp9"),
            (32, 32),
            0,
        ),
        (Format::PngSeq, "png/%03d.png", None, (32, 32), 0),
        (Format::Gif, "a.gif", None, (32, 32), 0),
    ] {
        let out = dir.join(out);
        let mut child = Command::new("ffmpeg")
            .args(format.encoder_args(width, height, 30.0, true))
            .arg(&out)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        for _ in 0..3 {
            std::io::Write::write_all(&mut stdin, &frame(width, height)).unwrap();
        }
        drop(stdin);
        assert!(
            child.wait().unwrap().success(),
            "{format:?} {width}x{height}"
        );

        let input = match format {
            Format::PngSeq => dir.join("png/001.png"),
            _ => out,
        };
        if decoder.is_some() || matches!(format, Format::Mp4 | Format::MovProres4444) {
            let stream = &ffprobe_json(&input)["streams"][0];
            let tags = ["color_space", "color_primaries", "color_transfer"].map(|k| &stream[k]);
            assert_eq!(tags, ["bt709"; 3], "{format:?}");
        }
        let mut decode = Command::new("ffmpeg");
        decode.args(["-v", "error"]);
        if let Some(decoder) = decoder {
            decode.args(["-c:v", decoder]);
        }
        let rgba = decode
            .arg("-i")
            .arg(&input)
            .args([
                "-frames:v",
                "1",
                "-vf",
                &format!("format=rgba,crop={width}:{height}:0:0"),
            ])
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .output()
            .unwrap()
            .stdout;
        let pixel = |x: u32| &rgba[((height / 2 * width + x) * 4) as usize..][..4];
        assert_eq!(pixel(2)[3], left_alpha, "{format:?} left alpha");
        let right = pixel(width - 3);
        let close = right
            .iter()
            .zip([32, 192, 64, 255])
            .all(|(&a, b)| a.abs_diff(b) <= 4);
        assert!(close, "{format:?} {width}x{height} right: {right:?}");
    }
}

#[test]
fn ffmpeg_version_parses_releases_and_skips_git_builds() {
    for (line, version) in [
        (
            "ffmpeg version 8.0.1-3ubuntu2 Copyright (c) 2000-2025",
            Some((8, 0)),
        ),
        ("ffmpeg version 6.0 Copyright (c) 2000-2023", Some((6, 0))),
        ("ffmpeg version n7.1 Copyright", Some((7, 1))),
        ("ffmpeg version N-113000-g1234abcd Copyright", None),
    ] {
        assert_eq!(ffmpeg_version(line), version, "{line}");
    }
}
