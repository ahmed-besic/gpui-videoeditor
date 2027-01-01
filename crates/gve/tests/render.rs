//! End to end through the `gve` binary: video clips with their audio, and transparent output.
//! Fixtures are generated with ffmpeg into a temp dir per test.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("gve-render-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs a command and returns its stdout, failing the test on a non-zero exit.
fn run(program: &str, args: &[&str]) -> Vec<u8> {
    let output = Command::new(program).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{program} {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn gve(args: &[&str]) {
    run(env!("CARGO_BIN_EXE_gve"), args);
}

#[test]
fn rendered_clip_audio_stays_in_sync_with_its_frames() {
    // Given a clip whose frame 15 (0.5 s) is white, with a click at 0.5 s in its own audio,
    // trimmed by 0.2 s: its flash and click both land at 0.3 s, frame 9.
    let dir = TempDir::new("sync");
    let path = |name: &str| dir.0.join(name).to_str().unwrap().to_owned();
    let video = "color=black:s=64x64:r=30:d=1,\
                 drawbox=enable='eq(n\\,15)':w=iw:h=ih:color=white:t=fill";
    let audio = "aevalsrc='if(between(t\\,0.5\\,0.51)\\,0.9*sin(2*PI*2000*t)\\,0)':s=48000:d=1";
    let clip = path("clip.mp4");
    let args = format!("-y -v error -f lavfi -i {video} -f lavfi -i {audio} -c:v libx264 -c:a aac");
    run(
        "ffmpeg",
        &[args.split(' ').collect(), vec![clip.as_str()]].concat(),
    );
    fs::write(
        dir.0.join("scene.tsx"),
        r#"export const meta = { width: 64, height: 64, fps: 30, duration: 0.6 };
           export default () => <video src="clip.mp4" trimStart={0.2} class="size-full" />;"#,
    )
    .unwrap();

    // When it's rendered to MP4,
    gve(&["render", &path("scene.tsx"), "-o", &path("out.mp4")]);

    // then the output has the clip's audio, and the flash frame and the click coincide.
    let out = path("out.mp4");
    let decode = |format: &[&str]| run("ffmpeg", &[&["-v", "error", "-i", &out], format].concat());
    let luma = decode(&["-f", "rawvideo", "-pix_fmt", "gray", "-"]);
    let brightness: Vec<u32> = luma
        .chunks_exact(64 * 64)
        .map(|frame| frame.iter().map(|&y| u32::from(y)).sum())
        .collect();
    assert_eq!(brightness.len(), 18);
    let flash = (0..brightness.len())
        .max_by_key(|&i| brightness[i])
        .unwrap();
    assert_eq!(flash, 9, "the flash shows at frame {flash}");

    let pcm = decode(&["-ac", "1", "-f", "f32le", "-"]);
    let samples: Vec<f32> = pcm
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    let onset = samples
        .iter()
        .position(|s| s.abs() > 0.3)
        .expect("no click");
    let offset_ms = (onset as f64 / 48_000.0 - 0.3) * 1000.0;
    assert!(
        offset_ms.abs() < 1.0,
        "the click is {offset_ms:.2} ms off the flash"
    );
}

#[test]
fn transparent_frame_has_straight_alpha_where_painted_and_none_elsewhere() {
    // Given a scene without a background and a white box at 80% opacity,
    let dir = TempDir::new("alpha");
    let (scene, out) = (dir.0.join("scene.tsx"), dir.0.join("frame.png"));
    fs::write(
        &scene,
        r#"export const meta = { width: 32, height: 32, fps: 30, duration: 1 };
           export default () => <div class="size-full"><div class="size-4 bg-white/80" /></div>;"#,
    )
    .unwrap();

    // when a transparent frame is rendered,
    let (scene, out) = (scene.to_str().unwrap(), out.to_str().unwrap());
    gve(&["frame", scene, "--t", "0", "--transparent", "-o", out]);

    // then the box keeps its color at 80% alpha and the rest is fully transparent.
    let image = image::open(Path::new(out)).unwrap().into_rgba8();
    assert_eq!(image.get_pixel(8, 8).0, [255, 255, 255, 204]);
    assert_eq!(image.get_pixel(24, 24).0, [0, 0, 0, 0]);
}

#[test]
fn z_index_reorders_the_paint_of_siblings_only() {
    // A red square, then a blue one over its right half, on a parent's gradient: which one is
    // on top where they overlap?
    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    let red = |class: &str, style: &str| {
        format!(r#"<div class="size-8 bg-[#f00] {class}" style={{{{ {style} }}}} />"#)
    };
    let blue = |class: &str| format!(r#"<div class="-ml-4 size-8 bg-[#00f] {class}" />"#);
    let cases = [
        (red("", ""), blue(""), BLUE),
        (red("z-10", ""), blue(""), RED),
        (red("z-10", ""), blue("z-10"), BLUE),
        (red("", ""), blue("-z-10"), RED),
        (red("z-0", "zIndex: 6"), blue("z-[5]"), RED),
        // A child stays in its parent's place.
        (format!("<div>{}</div>", red("z-50", "")), blue(""), BLUE),
    ];
    let rows: String = cases
        .iter()
        .map(|(red, blue, _)| {
            format!(r#"<div class="flex bg-linear-to-r from-white to-white">{red}{blue}</div>"#)
        })
        .collect();
    let dir = TempDir::new("z-index");
    let (scene, out) = (dir.0.join("scene.tsx"), dir.0.join("frame.png"));
    fs::write(
        &scene,
        format!(
            r#"export const meta = {{ width: 64, height: {}, fps: 30, duration: 1 }};
               export default () => <div class="size-full">{rows}</div>;"#,
            32 * cases.len()
        ),
    )
    .unwrap();

    let (scene, out) = (scene.to_str().unwrap(), out.to_str().unwrap());
    gve(&["frame", scene, "--t", "0", "-o", out]);

    let image = image::open(Path::new(out)).unwrap().into_rgba8();
    for (i, (red, blue, top)) in cases.iter().enumerate() {
        let row = [8, 24, 40].map(|x| image.get_pixel(x, 32 * i as u32 + 16).0);
        assert_eq!(row, [RED, *top, BLUE], "{red}{blue}");
    }
}

#[test]
fn mistakes_fail_before_the_render_finishes_and_leave_no_output() {
    // Given a 2 s scene (60 frames) with a clip that has audio,
    let dir = TempDir::new("fail");
    let clip = dir.0.join("clip.mp4");
    let args = "-y -v error -f lavfi -i testsrc2=s=32x32:r=30:d=2 -f lavfi -i sine=d=2 -c:a aac";
    run(
        "ffmpeg",
        &[args.split(' ').collect(), vec![clip.to_str().unwrap()]].concat(),
    );
    let cases = [
        // (scene body, output, extra flags, expected error)
        (
            r#"<audio src="missing.wav" />"#,
            "out.mp4",
            "",
            r#"<audio src="missing.wav">"#,
        ),
        (
            r#"<div><video src="clip.mp4" /><video src="clip.mp4" /></div>"#,
            "out.mp4",
            "",
            "give each <video>/<audio> a distinct key prop",
        ),
        (
            r#"<video src="clip.mp4" />"#,
            "out.mkv",
            "",
            "out.mkv can't hold audio",
        ),
        (
            r#"<div class="size-4 bg-white" />"#,
            "single.png",
            "--format png-seq",
            "frame number pattern",
        ),
        (
            r#"<div class="size-4 bg-white" />"#,
            "alpha.mp4",
            "--format webm-vp9-alpha",
            "writes .webm",
        ),
    ];
    for (body, out, flags, expected) in cases {
        let scene = dir.0.join("scene.tsx");
        fs::write(
            &scene,
            format!(
                "export const meta = {{ width: 32, height: 32, fps: 30, duration: 2 }};\n\
                 export default () => {body};"
            ),
        )
        .unwrap();

        // When it's rendered,
        let out_path = dir.0.join(out);
        let output = Command::new(env!("CARGO_BIN_EXE_gve"))
            .args([
                "render",
                scene.to_str().unwrap(),
                "-o",
                out_path.to_str().unwrap(),
            ])
            .args(flags.split_whitespace())
            .output()
            .unwrap();

        // then it fails on the first frame that shows the mistake, naming it, and writes nothing.
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{body} -o {out} rendered");
        assert!(stderr.contains(expected), "{body} -o {out}: {stderr}");
        assert!(
            !stderr.contains("frames="),
            "{body} -o {out} rendered every frame: {stderr}"
        );
        let mut left: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["clip.mp4", "scene.tsx"], "{body} -o {out}");
    }
}

#[test]
fn rendering_audio_leaves_only_the_output_or_nothing_on_failure() {
    // Given a good audio file and one that only fails once it's mixed, after the frames,
    let dir = TempDir::new("audio-temps");
    let tone = dir.0.join("tone.wav");
    let args = ["-y", "-v", "error", "-f", "lavfi", "-i", "sine=d=1"];
    run("ffmpeg", &[&args[..], &[tone.to_str().unwrap()]].concat());
    fs::write(dir.0.join("bad.wav"), "not audio").unwrap();
    for (src, ok) in [("tone.wav", true), ("bad.wav", false)] {
        let scene = dir.0.join("scene.tsx");
        fs::write(
            &scene,
            format!(
                "export const meta = {{ width: 16, height: 16, fps: 30, duration: 1 }};\n\
                 export default () => <audio src=\"{src}\" />;"
            ),
        )
        .unwrap();

        // when each is rendered,
        let out = dir.0.join("out.mp4");
        let status = Command::new(env!("CARGO_BIN_EXE_gve"))
            .args([
                "render",
                scene.to_str().unwrap(),
                "-o",
                out.to_str().unwrap(),
            ])
            .output()
            .unwrap()
            .status;

        // then the output appears only on success, and no temp video or audio is left.
        assert_eq!(status.success(), ok, "{src}");
        let mut left: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with('.') || name == "out.mp4")
            .collect();
        left.sort();
        assert_eq!(left, if ok { vec!["out.mp4"] } else { vec![] }, "{src}");
        let _ = fs::remove_file(&out);
    }
}

#[test]
fn png_sequence_files_are_numbered_by_frame() {
    // Given a scene, when frames 3..5 are rendered as a PNG sequence,
    let dir = TempDir::new("pngseq");
    let scene = dir.0.join("scene.tsx");
    fs::write(
        &scene,
        r#"export const meta = { width: 16, height: 16, fps: 30, duration: 1 };
           export default () => <div class="size-full bg-white" />;"#,
    )
    .unwrap();
    let pattern = dir.0.join("f-%03d.png");
    let (scene, pattern) = (scene.to_str().unwrap(), pattern.to_str().unwrap());
    gve(&[
        "render", scene, "--format", "png-seq", "--range", "3..5", "-o", pattern,
    ]);

    // then the files are those frames' numbers.
    let mut files: Vec<_> = fs::read_dir(&dir.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".png"))
        .collect();
    files.sort();
    assert_eq!(files, ["f-003.png", "f-004.png"]);
}

#[test]
fn an_odd_size_fails_mp4_before_rendering_and_renders_in_formats_that_take_it() {
    // Given a 33x31 scene,
    let dir = TempDir::new("odd");
    let scene = dir.0.join("scene.tsx");
    fs::write(
        &scene,
        r#"export const meta = { width: 33, height: 31, fps: 30, duration: 0.1 };
           export default () => <div class="size-full bg-white" />;"#,
    )
    .unwrap();
    for (flags, out, ok) in [
        ("", "a.mp4", false),
        ("--quality lossless", "b.mp4", true),
        ("--format mov-prores4444", "c.mov", true),
        ("--format webm-vp9-alpha", "d.webm", true),
        ("--format png-seq", "e-%03d.png", true),
        ("--format gif", "f.gif", true),
    ] {
        // when it's rendered,
        let out_path = dir.0.join(out);
        let output = Command::new(env!("CARGO_BIN_EXE_gve"))
            .args([
                "render",
                scene.to_str().unwrap(),
                "-o",
                out_path.to_str().unwrap(),
            ])
            .args(flags.split_whitespace())
            .output()
            .unwrap();

        // then x264's yuv420p fails up front, naming the even size; the rest render.
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.success(), ok, "{flags}: {stderr}");
        if !ok {
            assert!(
                stderr.contains("set meta's width: 32, height: 30,") && !stderr.contains("ffmpeg"),
                "{stderr}"
            );
            assert!(!out_path.exists());
        }
    }
}

#[test]
fn a_draft_is_smaller_with_fewer_frames_and_lays_out_the_same() {
    // Given a 4:5 scene at 60 fps with motion blur: rows with 1 px borders over a white bar,
    let dir = TempDir::new("draft");
    let scene = dir.0.join("scene.tsx");
    fs::write(
        &scene,
        r#"export const meta = { width: 1080, height: 1350, fps: 60, duration: 0.5, motionBlur: {} };
           export default ({ t }) => <div class="size-full bg-black">
             {Array.from({ length: 12 }, () => <div class="h-auto border border-black"><div class="h-[21px]" /></div>)}
             <div class="h-[400px] bg-white" style={{ x: t }} />
           </div>;"#,
    )
    .unwrap();
    let scene = scene.to_str().unwrap();
    let mp4 = dir.0.join("draft.mp4");
    let mp4 = mp4.to_str().unwrap();

    // when it's rendered as a draft,
    gve(&["render", scene, "--quality", "draft", "-o", mp4]);

    // then it's 540p with even sides, as long as the video, at 30 fps or fewer,
    let stream = "stream=width,height,r_frame_rate,duration";
    let probe = run(
        "ffprobe",
        &["-v", "error", "-show_entries", stream, "-of", "csv=p=0", mp4],
    );
    let probe = String::from_utf8(probe).unwrap();
    let fields: Vec<_> = probe.trim().split(',').collect();
    let [width, height, fps, duration] = fields[..] else {
        panic!("{probe}");
    };
    assert_eq!((width, height), ("540", "674"));
    assert!(["30/1", "20/1"].contains(&fps), "{fps}");
    assert_eq!(duration.parse(), Ok(0.5));

    // and the bar is where the full size has it: at 12 rows of 23 px.
    let luma = run(
        "ffmpeg",
        &[
            "-v", "error", "-i", mp4, "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "gray", "-",
        ],
    );
    let bar = luma.chunks(540).position(|row| row[270] > 128);
    assert_eq!(bar, Some(12 * 23 / 2));
}

#[test]
fn a_missing_font_weight_warns_once_naming_the_face_used() {
    // Given text asking for faces the bundled families lack, twice each,
    let dir = TempDir::new("faces");
    let (scene, out) = (dir.0.join("scene.tsx"), dir.0.join("frame.png"));
    fs::write(
        &scene,
        r#"export const meta = { width: 64, height: 64, fps: 30, duration: 1 };
           export default () => (
             <div>
               <p class="font-serif font-semibold">a</p>
               <p class="font-serif font-semibold">b</p>
               <p class="font-light italic">c <b>d</b></p>
               <p class="font-light">e <span class="font-medium">f</span></p>
               <p class="font-extrabold italic">g</p>
               <p class="font-[Inter] font-extrabold italic">h</p>
             </div>
           );"#,
    )
    .unwrap();

    // when a frame is rendered,
    let output = Command::new(env!("CARGO_BIN_EXE_gve"))
        .args(["frame", scene.to_str().unwrap(), "--t", "0", "-o"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(output.status.success());

    // then each missing face warns once with its substitute, and bundled faces don't warn.
    let stderr = String::from_utf8_lossy(&output.stderr);
    let warnings: Vec<_> = stderr
        .lines()
        .filter(|l| l.starts_with("warning:"))
        .collect();
    for expected in [
        "IBM Plex Serif has no 600 face (bundled or in fonts/); its text uses 700",
        "IBM Plex Sans has no 300 italic face (bundled or in fonts/); its text uses 400 italic",
        "IBM Plex Sans has no 800 italic face (bundled or in fonts/); its text uses 700 italic",
        "Inter has no 800 italic face (bundled or in fonts/); its text uses 800",
    ] {
        let count = warnings.iter().filter(|w| w.ends_with(expected)).count();
        assert_eq!(count, 1, "{expected}\n{stderr}");
    }
    assert_eq!(warnings.len(), 4, "{stderr}");
}

#[test]
fn default_text_draws_real_800_and_900_weights() {
    // Given a project without fonts of its own,
    let dir = TempDir::new("heavy");
    let frame = |body: &str| {
        let (frame, stderr) = text_frame(&dir, body);
        assert!(!stderr.contains("warning:"), "{body}: {stderr}");
        frame
    };

    // when default text is drawn at 700, 800 and 900,
    let inks = ["font-bold", "font-extrabold", "font-black"].map(|weight| {
        let frame = frame(&format!(r#"<p class="{weight}">Habm 12</p>"#));
        frame.pixels().map(|p| u64::from(255 - p.0[0])).sum::<u64>()
    });

    // then each is heavier than the one before, without a warning,
    assert!(inks.is_sorted_by(|a, b| a < b), "{inks:?}");
    // and regular text inside heavy text looks as it does anywhere else.
    let regular = frame("<p>Habm 12</p>");
    for nested in [
        r#"<div class="font-black"><p class="font-normal">Habm 12</p></div>"#,
        r#"<p><span class="font-black"><span class="font-normal">Habm 12</span></span></p>"#,
    ] {
        assert!(frame(nested) == regular, "{nested}");
    }
}

#[test]
fn an_italic_inter_in_fonts_adds_to_the_bundled_upright() {
    // Given a project whose only font is an italic Inter, and one without fonts,
    let italic = TempDir::new("italic");
    let font = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Inter-Italic-subset.woff2");
    fs::create_dir(italic.0.join("fonts")).unwrap();
    fs::copy(font, italic.0.join("fonts/Inter-Italic.woff2")).unwrap();
    let bundled = TempDir::new("no-italic");

    // when heavy text is drawn upright in both,
    let upright = r#"<p class="font-black">Habm 12</p>"#;
    let (own, stderr) = text_frame(&italic, upright);

    // then it's the bundled Inter, and italics are the project's, without a warning.
    assert!(own == text_frame(&bundled, upright).0, "{stderr}");
    let (_, stderr) = text_frame(&italic, r#"<p class="font-black italic">Habm 12</p>"#);
    assert!(!stderr.contains("warning:"), "{stderr}");
}

/// A project in `dir` with the test fonts (a subset of Inter's variable font, as WOFF2) in its
/// `fonts/` folder.
fn font_project(name: &str) -> TempDir {
    let dir = TempDir::new(name);
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Inter-subset.woff2");
    fs::create_dir(dir.0.join("fonts")).unwrap();
    fs::copy(fixture, dir.0.join("fonts/Inter.woff2")).unwrap();
    dir
}

/// Renders `body` (JSX) on a white 320×96 frame in `dir`'s project: the frame and stderr.
fn text_frame(dir: &TempDir, body: &str) -> (image::RgbaImage, String) {
    let (scene, out) = (dir.0.join("scene.tsx"), dir.0.join("frame.png"));
    fs::write(
        &scene,
        format!(
            r#"export const meta = {{ width: 320, height: 96, fps: 30, duration: 1 }};
               export default () => <div class="size-full bg-white text-black text-[32px]">{body}</div>;"#
        ),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gve"))
        .args(["frame", scene.to_str().unwrap(), "--t", "0", "-o"])
        .arg(&out)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "{stderr}");
    (image::open(&out).unwrap().into_rgba8(), stderr)
}

#[test]
fn a_woff2_font_in_fonts_draws_its_family_instead_of_the_bundled_one() {
    // Given a project whose Inter is a WOFF2 file without a Q, and one with the bundled Inter,
    let own = font_project("woff2");
    let bundled = TempDir::new("no-fonts");

    for class in ["font-[Inter]", "font-sans font-black"] {
        // when text is drawn in Inter in both,
        let frame = |dir, text| {
            let (frame, stderr) = text_frame(dir, &format!(r#"<p class="{class}">{text}</p>"#));
            assert!(!stderr.contains("warning:"), "{class}: {stderr}");
            frame
        };

        // then the project's own draws it: its Q comes from another font.
        assert!(frame(&own, "Q") != frame(&bundled, "Q"), "{class}");
    }

    // and the glyphs it has are its own.
    let (inter, _) = text_frame(&own, r#"<p class="font-[Inter]">Habm 12</p>"#);
    let (sans, _) = text_frame(&own, r#"<p class="font-sans">Habm 12</p>"#);
    assert_ne!(inter, sans);
}

/// Two weights and an italic of the bundled IBM Plex Serif, named `family`: the regular in
/// Unicode and the others in Mac Roman only, like Helvetica Neue's faces.
fn plex_faces(family: &str) -> Vec<Vec<u8>> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/ibm-plex-serif");
    let utf16 = family.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let renamed = |(style, [platform, encoding, language], name): (_, [u16; 3], Vec<u8>)| {
        // A name table with the name as the family (1) and the PostScript name (6).
        let record = |id| [platform, encoding, language, id, name.len() as u16, 0];
        let head = [&[0, 2, 6 + 2 * 12][..], &record(1), &record(6)].concat();
        let table = [head.into_iter().flat_map(u16::to_be_bytes).collect(), name].concat();
        let mut font = fs::read(dir.join(format!("IBMPlexSerif-{style}.ttf"))).unwrap();
        let entry = font.windows(4).position(|tag| tag == b"name").unwrap();
        let at = u32::from_be_bytes(font[entry + 8..entry + 12].try_into().unwrap()) as usize;
        font[at..at + table.len()].copy_from_slice(&table);
        font[entry + 12..entry + 16].copy_from_slice(&(table.len() as u32).to_be_bytes());
        font
    };
    let faces = [
        ("Regular", [3, 1, 0x409], utf16),
        ("Bold", [1, 0, 0], family.into()),
        ("Italic", [1, 0, 0], family.into()),
    ];
    faces.map(renamed).into()
}

/// The fonts as one `.ttc`: a header, then the files with their table offsets moved.
fn collection(fonts: &[Vec<u8>]) -> Vec<u8> {
    let mut header = [b"ttcf".as_slice(), &[0, 1, 0, 0], &(fonts.len() as u32).to_be_bytes()].concat();
    let mut faces = Vec::new();
    for font in fonts {
        let start = (12 + 4 * fonts.len() + faces.len()) as u32;
        header.extend(start.to_be_bytes());
        let mut font = font.clone();
        let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
        for record in font[12..12 + 16 * tables].chunks_exact_mut(16) {
            let offset = u32::from_be_bytes(record[8..12].try_into().unwrap());
            record[8..12].copy_from_slice(&(start + offset).to_be_bytes());
        }
        faces.extend(font);
    }
    [header, faces].concat()
}

#[test]
fn faces_of_a_font_collection_draw_like_separate_files() {
    // Given three faces as .ttf files, and as a .ttc after a broken face and private ones,
    let [separate, together] = ["ttf", "ttc"].map(|name| {
        let dir = TempDir::new(name);
        fs::create_dir(dir.0.join("fonts")).unwrap();
        dir
    });
    let faces = plex_faces("XBM Plex Serif");
    for (i, face) in faces.iter().enumerate() {
        fs::write(separate.0.join(format!("fonts/{i}.ttf")), face).unwrap();
    }
    let broken = vec![0; 12];
    let all = [vec![broken], plex_faces(".BM Plex Serif"), faces].concat();
    fs::write(together.0.join("fonts/plex.ttc"), collection(&all)).unwrap();

    // when each is drawn as text and in an SVG,
    for (class, svg) in [
        ("", ""),
        ("font-bold", r#"fontWeight="700""#),
        ("italic", r#"fontStyle="italic""#),
    ] {
        let body = format!(
            r#"<p class="font-[XBM_Plex_Serif] {class}">Habm 12</p>
               <svg width="300" height="40"><text y="30" fontFamily="XBM Plex Serif" {svg}>Habm 12</text></svg>"#
        );
        let (expected, _) = text_frame(&separate, &body);
        let (frame, stderr) = text_frame(&together, &body);

        // then it looks the same, and the only warning is about the broken face.
        assert_eq!(stderr.matches("warning:").count(), 1, "{class}: {stderr}");
        assert!(stderr.contains("plex.ttc: skipped a broken face"), "{class}: {stderr}");
        assert!(frame == expected, "{class}");
    }

    // The private family isn't there.
    let (_, stderr) = text_frame(&together, r#"<p class="font-[.BM_Plex_Serif]">Habm 12</p>"#);
    assert!(stderr.contains("'.BM Plex Serif' isn't bundled"), "{stderr}");
}

#[test]
fn a_broken_font_collection_is_skipped_with_a_warning() {
    // Given a .ttc that claims more faces than it has room for,
    let dir = TempDir::new("broken-ttc");
    fs::create_dir(dir.0.join("fonts")).unwrap();
    let mut font = collection(&plex_faces("XBM Plex Serif"));
    font[8..12].fill(0xff);
    fs::write(dir.0.join("fonts/broken.ttc"), font).unwrap();

    // when text is drawn, then the frame renders and the warning names the file.
    let (_, stderr) = text_frame(&dir, "<p>Habm 12</p>");
    assert!(stderr.contains("broken.ttc: not a usable font"), "{stderr}");
}

#[test]
fn a_variable_font_draws_each_weight_on_its_axis() {
    // Given Inter's variable font (one file, weights 100 to 900),
    let dir = font_project("variable");

    // when the same text is drawn at increasing weights,
    let ink = |weight: &str| {
        let body = format!(r#"<p class="font-[Inter] {weight}">Habm 12</p>"#);
        let (frame, stderr) = text_frame(&dir, &body);
        assert!(!stderr.contains("warning:"), "{weight}: {stderr}");
        frame.pixels().map(|p| u64::from(255 - p.0[0])).sum::<u64>()
    };
    let inks = [
        "font-normal",
        "font-medium",
        "font-semibold",
        "font-[650]",
        "font-bold",
    ]
    .map(ink);

    // then each is drawn heavier than the one before, without a missing-face warning.
    assert!(inks.is_sorted_by(|a, b| a < b), "{inks:?}");
}

#[test]
fn font_feature_classes_turn_on_opentype_features() {
    // Given Inter, whose cv11 feature draws a single-storey a,
    let dir = font_project("features");
    let frame = |class: &str| {
        let (frame, stderr) =
            text_frame(&dir, &format!(r#"<p class="font-[Inter] {class}">aaa</p>"#));
        assert!(!stderr.contains("warning:"), "{class}: {stderr}");
        frame
    };

    // when the text is drawn plainly and with cv11 through either class,
    let plain = frame("");
    let utility = frame("font-features-['cv11']");
    let property = frame("[font-feature-settings:'cv11'_1]");

    // then both classes draw the alternate.
    assert_ne!(plain, utility);
    assert_eq!(utility, property);
}

/// The leftmost and rightmost columns with dark pixels in `rows`, if any.
fn ink_columns(frame: &image::RgbaImage, rows: std::ops::Range<u32>) -> Option<(u32, u32)> {
    let mut dark =
        (0..frame.width()).filter(|&x| rows.clone().any(|y| frame.get_pixel(x, y).0[0] < 128));
    let first = dark.next()?;
    Some((first, dark.last().unwrap_or(first)))
}

#[test]
fn a_centred_wrapped_row_sits_where_its_words_would_alone() {
    // Given a centred line that wraps after "Revenue grew" (rows are 48px),
    let dir = TempDir::new("centred");
    let p = |text: &str| format!(r#"<p class="w-[240px] text-center">{text}</p>"#);
    let (wrapped, _) = text_frame(&dir, &p("Revenue grew fast"));

    // when its first row is compared with those words on their own,
    let (alone, _) = text_frame(&dir, &p("Revenue grew"));

    // then the row is centred the same: the space it wrapped at doesn't count.
    assert!(
        ink_columns(&wrapped, 48..96).is_some(),
        "the text should wrap"
    );
    assert_eq!(ink_columns(&wrapped, 0..48), ink_columns(&alone, 0..48));
}

#[test]
fn balanced_text_splits_into_even_rows() {
    // Given a line that wraps after "Revenue grew", leaving "forty" alone (rows are 48px),
    let dir = TempDir::new("balance");
    let unevenness = |class: &str| {
        let body = format!(r#"<p class="w-[220px] {class}">Revenue grew forty</p>"#);
        let (frame, _) = text_frame(&dir, &body);
        let width = |rows| ink_columns(&frame, rows).map(|(left, right)| right - left);
        width(0..48)
            .unwrap()
            .abs_diff(width(48..96).expect("two rows"))
    };

    // when it's balanced, then its two rows come out closer in length.
    assert!(unevenness("text-balance") < unevenness("") / 2);
}

#[test]
fn a_clamp_on_balanced_text_keeps_its_balanced_rows() {
    // Given balanced text that takes two rows,
    let dir = TempDir::new("balance-clamp");
    let p = |class: &str| {
        format!(r#"<p class="w-[220px] text-balance {class}">Revenue grew forty</p>"#)
    };
    let (balanced, _) = text_frame(&dir, &p(""));

    // when it's also clamped to two rows,
    let (clamped, _) = text_frame(&dir, &p("line-clamp-2"));

    // then it's drawn as without the clamp.
    assert!(clamped == balanced, "the clamp changed the rows");
}

#[test]
fn an_underline_starting_at_a_wrap_stays_right_of_the_words_before_it() {
    // Given text that wraps after "Revenue grew " (rows are 48px), the rest underlined,
    let dir = TempDir::new("underline-wrap");
    let p = |class: &str| {
        format!(r#"<p class="w-[240px]">Revenue grew<span class="{class}"> fast</span></p>"#)
    };
    let (underlined, _) = text_frame(&dir, &p("underline"));
    let (plain, _) = text_frame(&dir, &p(""));
    assert!(
        ink_columns(&plain, 48..96).is_some(),
        "the text should wrap"
    );

    // when the first rows are compared,
    let (_, grew_end) = ink_columns(&plain, 0..48).unwrap();
    let changed = (0..plain.width())
        .filter(|&x| (0..48).any(|y| underlined.get_pixel(x, y) != plain.get_pixel(x, y)));

    // then the underline there (under the space) doesn't reach back under "grew".
    assert!(changed.into_iter().all(|x| x > grew_end));
}

#[test]
fn font_features_inherit_like_css() {
    // Given Inter (cv11: a single-storey a; tnum: wider digits),
    let dir = font_project("feature-inheritance");
    let frame = |body: &str| text_frame(&dir, body).0;

    // when an element sets one feature inside text that sets another,
    // then it keeps the inherited one, as if both were set on the whole text.
    for (nested, whole) in [
        (
            r#"<p class="font-[Inter] font-features-['cv11']">a<span class="tabular-nums">a1</span></p>"#,
            r#"<p class="font-[Inter] font-features-['cv11']">a<span class="font-features-['cv11'] tabular-nums">a1</span></p>"#,
        ),
        (
            r#"<p class="font-[Inter] tabular-nums">1<span class="font-features-['cv11']">a1</span></p>"#,
            r#"<p class="font-[Inter] tabular-nums">1<span class="font-features-['cv11'] tabular-nums">a1</span></p>"#,
        ),
        (
            r#"<div class="font-[Inter] font-features-['cv11']"><p class="tabular-nums">a1</p></div>"#,
            r#"<p class="font-[Inter] font-features-['cv11'] tabular-nums">a1</p>"#,
        ),
    ] {
        assert!(frame(nested) == frame(whole), "{nested}");
    }
}

/// How far the middles of the letters of `text_frame(body)`, all of them stems with a gap between
/// them, are from the straight line that fits them best: the farthest, in pixels.
fn baseline_unevenness(dir: &TempDir, body: &str) -> f64 {
    let (frame, _) = text_frame(dir, body);
    let mut stems: Vec<[f64; 3]> = Vec::new(); // sums of ink, ink × x and ink × y
    let mut in_stem = false;
    for x in 0..frame.width() {
        let column = (0..frame.height()).map(|y| (y, 255. - f64::from(frame.get_pixel(x, y)[0])));
        let (ink, moment) =
            column.fold((0., 0.), |(ink, m), (y, v)| (ink + v, m + v * f64::from(y)));
        if ink > 0. && !in_stem {
            stems.push([0.; 3]);
        }
        in_stem = ink > 0.;
        if let Some(stem) = stems.last_mut() {
            *stem = [
                stem[0] + ink,
                stem[1] + ink * f64::from(x),
                stem[2] + moment,
            ];
        }
    }
    let middles: Vec<_> = stems.iter().map(|[ink, x, y]| (x / ink, y / ink)).collect();
    assert_eq!(
        middles.len(),
        24,
        "{body}: the letters run together or are cut off"
    );
    let n = middles.len() as f64;
    let (mx, my) = middles
        .iter()
        .fold((0., 0.), |(a, b), (x, y)| (a + x / n, b + y / n));
    let slope = middles
        .iter()
        .map(|(x, y)| (x - mx) * (y - my))
        .sum::<f64>()
        / middles.iter().map(|(x, _)| (x - mx).powi(2)).sum::<f64>();
    middles
        .iter()
        .map(|(x, y)| (y - my - slope * (x - mx)).abs())
        .fold(0., f64::max)
}

#[test]
fn letters_of_turned_text_sit_on_a_straight_line() {
    let dir = TempDir::new("straight-baseline");
    for turned in ["rotate: 1.5", "rotateY: 50"] {
        let body = format!(
            r#"<div class="size-full" style={{{{ perspective: 300 }}}}><p class="absolute font-[Inter] text-[24px]"
               style={{{{ left: 20, top: 31, letterSpacing: 5, {turned} }}}}>{}</p></div>"#,
            "I".repeat(24)
        );
        let off = baseline_unevenness(&dir, &body);
        assert!(off < 0.2, "{turned}: a letter is {off:.2} px off the line");
    }
}

#[test]
fn enlarged_text_stays_put_as_its_turn_ends() {
    let dir = TempDir::new("turn-end");
    for axis in ["rotateY", "rotateX"] {
        let frame = |degrees: f32| {
            let body = format!(
                r#"<div class="size-full" style={{{{ perspective: 800 }}}}><p class="absolute font-[Inter] text-[17px]"
                   style={{{{ left: 110, top: 30, scale: 2, {axis}: {degrees} }}}}>Hello card</p></div>"#
            );
            text_frame(&dir, &body).0
        };
        let (turning, ended) = (frame(0.02), frame(0.));
        let changed = (turning.as_raw().iter().zip(ended.as_raw()))
            .map(|(a, b)| a.abs_diff(*b))
            .max();
        assert!(changed < Some(30), "{axis}: pixels change by {changed:?}");
    }
}
