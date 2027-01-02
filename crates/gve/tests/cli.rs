//! The agent loop through the `gve` binary: `check` catches each kind of mistake with a message
//! an agent can act on, `inspect` reports boxes after transforms, and `new` scaffolds a project
//! that checks clean.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use serde_json::{Value, json};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("gve-cli-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn scene(&self, source: &str) -> String {
        let path = self.0.join("scene.tsx");
        fs::write(&path, source).unwrap();
        path.to_str().unwrap().to_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn gve(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gve"))
        .args(args)
        .output()
        .unwrap()
}

/// `gve check --json`: the report and whether it exited 0.
fn check(scene: &str) -> (Value, bool) {
    let output = gve(&["check", scene, "--json"]);
    let report = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!("{e}: {}", String::from_utf8_lossy(&output.stderr));
    });
    (report, output.status.success())
}

/// The one problem `check` must report: kind, severity, and what its `at` and message contain.
type Expect = Option<(&'static str, &'static str, &'static str, &'static str)>;

#[test]
fn check_reports_each_mistake_once_and_nothing_else() {
    let card = |root_style: &str| {
        format!(
            r#"export const meta = {{ width: 1280, height: 720, fps: 30, duration: 3 }}
               export default ({{ t }}: {{ t: number }}) => (
                 <div class="size-full flex items-center justify-center" style={{{{ {root_style} }}}}>
                   <div class="w-[500px] h-[200px] p-8">
                     <h2 class="text-6xl">A headline that is far too long for this card</h2>
                   </div>
                 </div>
               )"#
        )
    };
    // A transition that takes the whole video.
    let scenes = |scene: &str| {
        format!(
            r#"import {{ linearTiming, Sequence, TransitionSeries }} from "gve"
               export const meta = {{ width: 1280, height: 720, fps: 30, duration: 2 }}
               const Scenes = ({{ a, b }}) => (
                 <TransitionSeries>
                   <TransitionSeries.Sequence duration={{2}}>{{a}}</TransitionSeries.Sequence>
                   <TransitionSeries.Transition timing={{linearTiming({{ duration: 2 }})}} />
                   <TransitionSeries.Sequence duration={{2}}>{{b}}</TransitionSeries.Sequence>
                 </TransitionSeries>
               )
               {scene}"#
        )
    };
    let cases: Vec<(&str, String, Expect)> = vec![
        (
            "text overflowing a card",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 2 }
               export default () => (
                 <div class="size-full flex items-center justify-center bg-slate-900 text-white">
                   <div id="card" class="w-[240px] h-[80px] p-4 bg-slate-700 text-2xl">
                     Revenue grew forty percent across every region this year
                   </div>
                 </div>
               )"#
            .into(),
            Some(("overflow", "warning", "#card > text[0]", "past the bottom of #card")),
        ),
        (
            "a heading overflowing a card",
            card(""),
            Some(("overflow", "warning", "div[0] > div[0] > div[0]", "past the bottom of div[0] > div[0]")),
        ),
        (
            "a heading overflowing a card under a slow camera move",
            card("scale: 1 + t * 0.02"),
            Some(("overflow", "warning", "div[0] > div[0] > div[0]", "past the bottom of div[0] > div[0]")),
        ),
        (
            "a centered title wider than the canvas",
            r#"export const meta = { width: 1080, height: 1920, fps: 30, duration: 2 }
               export default () => (
                 <div class="size-full flex flex-col items-center justify-center">
                   <h1 class="text-[160px] whitespace-nowrap">Ship it faster today</h1>
                 </div>
               )"#
            .into(),
            Some(("overflow", "warning", "div[0]", "can't hold div[0] > div[0]: it's")),
        ),
        (
            "a list taller than the canvas",
            r#"export const meta = { width: 1080, height: 1920, fps: 30, duration: 2 }
               const items = Array.from({ length: 20 }, (_, i) => `Reason ${i + 1}`)
               export default () => (
                 <div class="size-full flex flex-col justify-center gap-8 p-20">
                   <h1 class="text-8xl">Top reasons</h1>
                   {items.map((item) => <div class="text-6xl py-4">{item}</div>)}
                 </div>
               )"#
            .into(),
            Some(("overflow", "warning", "div[0]", "can't hold its content")),
        ),
        (
            "an element off the canvas",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 2 }
               export default () => (
                 <div class="size-full bg-slate-900 text-white">
                   <div class="absolute left-[520px] top-[40px] text-4xl whitespace-nowrap">Breaking news</div>
                 </div>
               )"#
            .into(),
            Some(("partly-offscreen", "warning", "div[0] > div[0]", "past the right edge of the canvas")),
        ),
        (
            "line-clamped text",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 2 }
               export default () => (
                 <div class="size-full p-10">
                   <p class="w-[300px] text-2xl line-clamp-2">This paragraph is much too long to fit in only two lines of this box</p>
                 </div>
               )"#
            .into(),
            Some(("truncated", "warning", "div[0] > div[0] > text[0]", "cut short")),
        ),
        (
            "text over text",
            r#"export const meta = { width: 1280, height: 720, fps: 30, duration: 2 }
               export default () => (
                 <div class="size-full">
                   <h1 class="absolute left-20 top-20 text-7xl">Quarterly results</h1>
                   <h2 class="absolute left-40 top-28 text-5xl">Revenue up 40%</h2>
                 </div>
               )"#
            .into(),
            Some(("overlap", "warning", "div[0] > div[0] > text[0]", "scene.tsx:5:20 div[0] > div[1] > text[0]")),
        ),
        (
            "a toast marked overlap-ok over a phone header",
            r#"import { Sequence } from "gve"
               export const meta = { width: 540, height: 960, fps: 30, duration: 3 }
               export default () => (
                 <div class="size-full bg-white">
                   <h1 class="px-8 pt-12 text-5xl">Messages</h1>
                   <Sequence name="Toast" from={1} class="overlap-ok">
                     <div class="m-6 rounded-2xl bg-slate-900 p-6 text-2xl text-white">New message from Ada</div>
                   </Sequence>
                 </div>
               )"#
            .into(),
            None,
        ),
        (
            "an overlap beside one marked overlap-ok",
            r#"export const meta = { width: 1280, height: 720, fps: 30, duration: 2 }
               export default () => (
                 <div class="size-full">
                   <h1 class="absolute left-20 top-20 text-7xl">Quarterly results</h1>
                   <h2 class="absolute left-40 top-28 text-5xl">Revenue up 40%</h2>
                   <div class="overlap-ok absolute left-20 top-20 bg-white text-5xl">New sale</div>
                 </div>
               )"#
            .into(),
            Some(("overlap", "warning", "div[0] > div[0] > text[0]", "scene.tsx:5:20 div[0] > div[1] > text[0]")),
        ),
        (
            "a caption over a title, each in its own sequence",
            r#"import { Sequence } from "gve"
               export const meta = { width: 1280, height: 720, fps: 30, duration: 3 }
               export default () => (
                 <div class="size-full">
                   <Sequence name="Title"><h1 class="absolute left-20 top-20 text-7xl">Quarterly results</h1></Sequence>
                   <Sequence name="Caption" from={1}><p class="absolute left-40 top-28 text-5xl">Revenue up 40%</p></Sequence>
                 </div>
               )"#
            .into(),
            Some(("overlap", "warning", "div[0] > sequence[0] > div[0] > text[0]", "sequence[1] > div[0] > text[0] \"Revenue up 40%\"")),
        ),
        (
            "a scene with its own background over one still running",
            r#"import { Sequence } from "gve"
               export const meta = { width: 1280, height: 720, fps: 30, duration: 3 }
               export default () => (
                 <div class="size-full bg-black text-white">
                   <Sequence><h1 class="text-7xl">Before</h1></Sequence>
                   <Sequence from={1} class="bg-slate-900"><h1 class="text-7xl">After</h1></Sequence>
                 </div>
               )"#
            .into(),
            None,
        ),
        (
            "a scene with a growing gradient background over one still running",
            r#"import { Sequence } from "gve"
               export const meta = { width: 1280, height: 720, fps: 30, duration: 3 }
               export default () => (
                 <div class="size-full bg-black text-white">
                   <Sequence><h1 class="absolute left-20 top-20 text-7xl">Before</h1></Sequence>
                   <Sequence from={1}>{(t: number) => <div class="size-full bg-linear-to-r from-slate-900 to-indigo-950" style={{ scale: 1 + t * 0.02 }}><h1 class="absolute left-20 top-20 text-7xl">After</h1></div>}</Sequence>
                 </div>
               )"#
            .into(),
            None,
        ),
        (
            "overlapping texts under a full-frame tint that blends",
            r#"export const meta = { width: 1280, height: 720, fps: 30, duration: 2 }
               export default () => (
                 <div class="size-full bg-slate-600 text-white">
                   <h1 class="absolute left-20 top-20 text-7xl">Quarterly results</h1>
                   <p class="absolute left-40 top-28 text-5xl">Revenue up 40%</p>
                   <div class="absolute inset-0 mix-blend-multiply"><div class="size-full bg-amber-100" /></div>
                 </div>
               )"#
            .into(),
            Some(("overlap", "warning", "div[0] > div[0] > text[0]", "\"Revenue up 40%\"")),
        ),
        (
            "the two scenes of a slow transition",
            scenes(
                r#"export default () => <Scenes a={<h1 class="text-7xl">Before</h1>} b={<h1 class="text-7xl">After</h1>} />"#,
            ),
            None,
        ),
        (
            "two texts of the scene a transition leaves",
            scenes(
                r#"export default () => <Sequence><Scenes a={<><h1 class="text-7xl">Before</h1><h2 class="absolute top-2 text-7xl">Beside</h2></>} b={<h1 class="text-7xl">After</h1>} /></Sequence>"#,
            ),
            Some(("overlap", "warning", "sequence[0] > div[0] > div[0] > div[0] > text[0]", "\"Beside\"")),
        ),
        (
            "a title over the scene a transition brings, inside a scene of another transition",
            scenes(
                r#"export default () => (
                 <Scenes
                   a={<><Scenes a={<h1 class="text-7xl">Before</h1>} b={<><h1 class="text-7xl">After</h1><p class="absolute top-60 text-7xl">Below</p></>} /><h2 class="absolute top-60 text-7xl">Title</h2></>}
                   b={<h1 class="text-7xl">Outer</h1>}
                 />
               )"#,
            ),
            Some(("overlap", "warning", "text[0]", "\"Title\"")),
        ),
        (
            "low contrast text marked overlap-ok",
            r#"export const meta = { width: 1280, height: 720, fps: 30, duration: 2 }
               export default () => (
                 <div class="size-full bg-slate-900"><p class="overlap-ok text-slate-700 text-5xl">Hard to read</p></div>
               )"#
            .into(),
            Some(("contrast", "warning", "div[0] > div[0] > text[0]", "hard to read")),
        ),
        (
            "low contrast text",
            r#"export const meta = { width: 1280, height: 720, fps: 30, duration: 2 }
               export default () => (
                 <div class="size-full flex items-center justify-center bg-slate-900">
                   <div class="p-10 bg-slate-800/80 text-slate-600 text-5xl">Hard to read</div>
                 </div>
               )"#
            .into(),
            Some(("contrast", "warning", "div[0] > div[0] > text[0]", "hard to read: contrast 2.0:1")),
        ),
        (
            "a sequence start written in frames",
            r#"import { Sequence } from "gve"
               export const meta = { width: 640, height: 360, fps: 30, duration: 10 }
               export default () => (
                 <div class="size-full">
                   <Sequence name="Outro" from={90}><h1>Bye</h1></Sequence>
                 </div>
               )"#
            .into(),
            Some(("sequence", "error", "Outro", "that's 3.00s at 30 fps")),
        ),
        (
            "an odd width, which mp4 can't encode",
            r#"export const meta = { width: 321, height: 180, fps: 30, duration: 1 }
               export default () => <div class="size-full bg-slate-900" />"#
                .into(),
            Some(("size", "error", "meta", "set meta's width: 320,")),
        ),
        (
            "module-level state",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 2 }
               let calls = 0
               export default () => {
                 calls += 1
                 return <div class="size-full">{`Frame ${calls}`}</div>
               }"#
            .into(),
            Some(("nondeterminism", "error", "div[0] > text[0]", "\"Frame 1\"")),
        ),
        (
            "an error only when time goes backward",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 2 }
let last = 0
export default ({ t }: { t: number }) => {
  if (t < last) throw new Error("time went backward")
  last = t
  return <div class="size-full" />
}"#
            .into(),
            Some(("nondeterminism", "error", "scene.tsx:4:", "Error: time went backward")),
        ),
        (
            "the same error, already thrown while sampling the sequence's edges",
            r#"import { Sequence } from "gve"
export const meta = { width: 640, height: 360, fps: 30, duration: 2 }
let last = 0
export default ({ t }: { t: number }) => {
  if (t < last) throw new Error("time went backward")
  last = t
  return <div class="size-full"><Sequence from={0.7} duration={0.6}><div /></Sequence></div>
}"#
            .into(),
            Some(("runtime", "error", "scene.tsx:5:", "Error: time went backward")),
        ),
        (
            "an unknown class",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 2 }
               export default () => <div class="size-full text-huge">Hello</div>"#
                .into(),
            Some(("style", "warning", "div[0]", "text-huge")),
        ),
        (
            "an event handler prop",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 2 }
               export default () => <div class="size-full" onClick={() => 1}>Hello</div>"#
                .into(),
            Some((
                "style",
                "warning",
                "<div onClick>",
                "event handlers and refs do nothing in a video; dropped",
            )),
        ),
        (
            "a runtime error",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 2 }
const items: { name: string }[] = []
export default ({ t }: { t: number }) => <div>{t > 1 ? items[0].name : "ok"}</div>"#
                .into(),
            Some(("runtime", "error", "scene.tsx:3:", "TypeError")),
        ),
        (
            "a missing video",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 2 }
               export default () => <div class="size-full"><video src="missing.mp4" class="size-full" /></div>"#
                .into(),
            Some(("frame", "error", "div[0] > video[0]", "missing.mp4")),
        ),
        // What isn't a mistake.
        (
            "module-level state that picks between two elements that draw the same",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 2 }
               let calls = 0
               export default () => calls++ % 2 ? <div class="size-full" /> : <div class="size-full" />"#
                .into(),
            None,
        ),
        (
            "text sliding in through the canvas edge",
            r#"import { interpolate, useTime } from "gve"
               export const meta = { width: 640, height: 360, fps: 30, duration: 3 }
               export default () => {
                 const x = interpolate(useTime(), [0, 1.2], [600, 0], { extrapolateRight: "clamp" })
                 return <div class="size-full p-10 text-5xl" style={{ x }}>Sliding title</div>
               }"#
            .into(),
            None,
        ),
        (
            "texts that wait off the canvas, slide in and leave again",
            r#"import { interpolate } from "gve"
               export const meta = { width: 640, height: 360, fps: 30, duration: 5 }
               export default ({ t }: { t: number }) => (
                 <div class="size-full text-3xl">
                   {["Plan", "Build", "Ship"].map((step, i) => {
                     const at = 1 + i * 0.4
                     const x = interpolate(t, [at, at + 0.3, 3, 3.3], [700, 0, 0, -700], { extrapolateLeft: "clamp", extrapolateRight: "clamp" })
                     return <p style={{ x }}>{step}</p>
                   })}
                 </div>
               )"#
            .into(),
            None,
        ),
        (
            "counters that wait off the canvas and count on their way in",
            r#"import { interpolate } from "gve"
               import { Counter } from "gve/kit"
               export const meta = { width: 1280, height: 720, fps: 30, duration: 3 }
               export default ({ t }: { t: number }) => {
                 const y = interpolate(t, [1, 1.4], [800, 0], { extrapolateLeft: "clamp", extrapolateRight: "clamp" })
                 return (
                   <div class="size-full bg-black text-white" style={{ y }}>
                     <Counter value={12480} prefix="$" delay={1} />
                     <Counter value={110} from={100} delay={1} mode="roll" />
                   </div>
                 )
               }"#
            .into(),
            None,
        ),
        (
            "a step that never comes onto the canvas, in the element another step is on it in",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 3 }
               export default ({ t }: { t: number }) => {
                 const [left, text] = t < 1.5 ? [900, "Plan it"] : [40, "Ship it"]
                 return <div class="size-full"><p class="absolute" style={{ left }}>{text}</p></div>
               }"#
            .into(),
            Some(("offscreen", "warning", "div[0] > div[0] > text[0]", "entirely outside")),
        ),
        (
            "a delayed wipe",
            r#"import { interpolate } from "gve"
               export const meta = { width: 1280, height: 720, fps: 30, duration: 3 }
               export default ({ t }: { t: number }) => {
                 const width = interpolate(t, [1.5, 2.5], [0, 1100], { extrapolateLeft: "clamp", extrapolateRight: "clamp" })
                 return (
                   <div class="size-full p-20">
                     <div class="overflow-hidden" style={{ width }}>
                       <div class="text-7xl whitespace-nowrap">Revealed with a wipe</div>
                     </div>
                   </div>
                 )
               }"#
            .into(),
            None,
        ),
        (
            "a box rotating near the edge",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 3 }
               export default ({ t }: { t: number }) => (
                 <div class="size-full">
                   <div class="absolute left-[480px] top-[200px] size-[150px] bg-sky-400" style={{ rotate: t * 36 }} />
                 </div>
               )"#
            .into(),
            None,
        ),
        (
            "a strip turned into the distance, past the viewer",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 1 }
               export default () => (
                 <div class="size-full bg-slate-900 text-white perspective-[300px]">
                   <div class="absolute left-[-480px] top-[60px] flex w-[1600px] flex-col gap-2 rotate-y-[50deg] bg-slate-700 p-4">
                     <p class="text-4xl">The first row of a long credits strip</p>
                     <p class="text-4xl">The second row of a long credits strip</p>
                     <p class="text-4xl">The third row of a long credits strip</p>
                   </div>
                 </div>
               )"#
            .into(),
            None,
        ),
        (
            "a progress bar inset from both sides",
            r#"import { ProgressBar } from "gve/kit"
               export const meta = { width: 1080, height: 1920, fps: 30, duration: 2 }
               export default () => <div class="size-full"><ProgressBar class="absolute top-[4%] inset-x-[8%] h-2" /></div>"#
                .into(),
            None,
        ),
        (
            "emoji no font has, beside a badge that leaves",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 2 }
               export default ({ t }: { t: number }) => (
                 <div class="size-full">
                   {t < 1 && <div class="absolute bottom-0">Live</div>}
                   <div class="absolute text-6xl">Hi ⏰ ✓ 📵</div>
                 </div>
               )"#
            .into(),
            Some(("missing-glyph", "warning", "div[0] > div[1] > text[0]", "font has ⏰ (U+23F0), 📵 (U+1F4F5)")),
        ),
        (
            "a star only the bundled Inter has, in Plex Sans and in Inter",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 1 }
               export default () => (
                 <div class="size-full text-6xl"><p>★</p><p class="font-black">★</p></div>
               )"#
            .into(),
            Some(("missing-glyph", "warning", "div[0] > div[0] > text[0]", "font has ★ (U+2605)")),
        ),
        (
            "an emoji Inter leaves to an emoji font in heavy text",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 1 }
               export default () => <div class="size-full text-6xl font-black">❤</div>"#
                .into(),
            Some(("missing-glyph", "warning", "div[0] > text[0]", "font has ❤ (U+2764)")),
        ),
        (
            "emoji typed out word by word",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 3 }
               const words = ["Go", "👨\u200d👩\u200d👧", "now", "日"]
               export default ({ t }: { t: number }) => (
                 <div class="size-full text-6xl">{words.slice(0, 1 + Math.floor(t * 2)).join(" ")}</div>
               )"#
            .into(),
            Some(("missing-glyph", "warning", "div[0] > text[0]", "font has 👨\u{200d}👩\u{200d}👧 (U+1F468 U+200D U+1F469 U+200D U+1F467), 日 (U+65E5) from 1.50s")),
        ),
        (
            "invisible and combining characters",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 1 }
               const text = "a\tb\nc\u00a0d\u2009e\u200bf\u200dg\u2060h\u00adi\ufeffj\u200ek\u2028l ✓\ufe0e ✓\ufe0f e\u0301"
               export default () => (
                 <div class="size-full text-2xl">
                   <p class="whitespace-pre-wrap">{text}</p>
                   <p class="font-serif">{text}</p>
                   <p class="font-mono">{text}</p>
                 </div>
               )"#
            .into(),
            None,
        ),
        (
            "a light line chart with series that end close together",
            r##"import { LineChart } from "gve/kit"
               export const meta = { width: 1920, height: 1080, fps: 30, duration: 3 }
               const line = (name, color, values) => ({ name, color, data: values.map((value, i) => ({ label: String(2021 + i), value })) })
               const series = [
                 line("Car", "#0369a1", [52, 41, 36, 29.4]),
                 line("Bus", "#b45309", [21, 9, 22, 27.8]),
                 line("Bike", "#047857", [6, 14, 28.1]),
                 line("Walking, including the walk to and from the nearest bus stop, tram stop or train station for everyone who works in the city", "#be185d", [18, 6, 20, 28.6]),
                 line("Ferry", "#6d28d9", []),
               ]
               export default () => (
                 <div class="size-full bg-white">
                   <div class="absolute left-20 top-20"><LineChart light series={series} width={1000} format={{ suffix: "%" }} /></div>
                 </div>
               )"##
                .into(),
            None,
        ),
        (
            "a clip without sound",
            r#"export const meta = { width: 640, height: 360, fps: 30, duration: 1 }
               export default () => <div class="size-full"><video src="silent.mp4" class="size-full" /></div>"#
                .into(),
            None,
        ),
        (
            "sounds that start later",
            r#"import { Sequence } from "gve"
               export const meta = { width: 640, height: 360, fps: 30, duration: 1 }
               export default () => (
                 <Sequence from={0.5}>{[0, 1, 2, 3, 4].map((i) => <audio src={`beep${i}.wav`} />)}</Sequence>
               )"#
            .into(),
            None,
        ),
    ];
    for (name, source, expect) in cases {
        let dir = TempDir::new(&name.replace(' ', "-"));
        if source.contains("silent.mp4") {
            let clip = dir.0.join("silent.mp4");
            let status = Command::new("ffmpeg")
                .args([
                    "-y",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=red:s=64x64:r=30:d=3",
                ])
                .args(["-c:v", "libx264", clip.to_str().unwrap()])
                .status()
                .unwrap();
            assert!(status.success());
        }
        if source.contains("beep") {
            // Several files: probing them all takes far longer than a slow frame.
            let status = Command::new("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i", "sine=d=0.2"])
                .args((0..5).map(|i| dir.0.join(format!("beep{i}.wav"))))
                .status()
                .unwrap();
            assert!(status.success());
        }
        let (report, ok) = check(&dir.scene(&source));
        let items = report["items"].as_array().unwrap();
        for item in items {
            for key in ["severity", "kind", "t", "at", "text", "message", "fix"] {
                assert!(item.get(key).is_some(), "{name}: no {key} in {item:#}");
            }
            // `size` is about `meta`; everything else here has a line to go to.
            assert!(
                item["kind"] == "size" || item["source"].is_string(),
                "{name}: {item:#}"
            );
        }
        let Some((kind, severity, at, message)) = expect else {
            assert!(ok && items.is_empty(), "{name}: {report:#}");
            continue;
        };
        assert_eq!(
            items.len(),
            1,
            "{name}: one problem, reported once: {report:#}"
        );
        let item = &items[0];
        assert_eq!(
            (item["kind"].as_str(), item["severity"].as_str()),
            (Some(kind), Some(severity)),
            "{name}: {item:#}"
        );
        assert!(
            item["at"].as_str().unwrap().contains(at),
            "{name}: {item:#}"
        );
        assert!(
            item["message"].as_str().unwrap().contains(message),
            "{name}: {item:#}"
        );
        assert_eq!(ok, severity == "warning", "{name}: exit status");
    }
}

#[test]
fn check_names_every_text_over_another_in_one_overlap() {
    let cover = |show: &str, text: &str| {
        format!(r#"{{{show} && <p class="absolute left-10 top-10">{text}</p>}}"#)
    };
    // (what, what lies over the base line, how each cover is named, in order)
    let cases = [
        (
            "covers that take turns in the same place",
            cover("t >= 1 && t < 2", "First cover") + &cover("t >= 3", "Second cover"),
            vec![("text overlaps", "First cover"), ("at 3.00s text overlaps", "Second cover")],
        ),
        (
            "a list that grows before the cover",
            "{Array.from({ length: Math.floor(t / 0.4) }, () => <div />)}".to_owned()
                + &cover("true", "Cover"),
            vec![("text overlaps", "Cover")],
        ),
        (
            "a counter with an element before it that leaves",
            "{t < 2 && <div />}".to_owned() + &cover("true", "{1000 + Math.floor(t) * 100}"),
            vec![("text overlaps", "1000")],
        ),
        (
            "words that arrive one by one",
            r#"<div class="absolute left-10 top-10 flex">
                 {["Every", "word", "covers"].map((w, i) => t >= i && <div>{w}</div>)}
               </div>"#
                .to_owned(),
            vec![("text overlaps", "Every")],
        ),
    ];
    for (name, covers, expect) in cases {
        let dir = TempDir::new(&name.replace(' ', "-"));
        let (report, _) = check(&dir.scene(&format!(
            r#"export const meta = {{ width: 640, height: 360, fps: 30, duration: 4 }}
               export default ({{ t }}: {{ t: number }}) => (
                 <div class="size-full bg-black text-white text-5xl">
                   <p class="absolute left-10 top-10">Base line</p>
                   {covers}
                 </div>
               )"#
        )));
        let items = report["items"].as_array().unwrap();
        assert_eq!(items.len(), 1, "{name}: {report:#}");
        assert_eq!(items[0]["kind"], "overlap", "{name}: {report:#}");
        let named: Vec<_> = items[0]["message"].as_str().unwrap().split("; ").collect();
        assert_eq!(named.len(), expect.len(), "{name}: {named:?}");
        for (named, (start, cover)) in named.iter().zip(expect) {
            assert!(named.starts_with(start) && named.contains(cover), "{name}: {named}");
        }
    }
}

#[test]
fn check_names_only_what_touches_a_text_when_another_takes_over_its_path() {
    let dir = TempDir::new("taken-over");
    let (report, _) = check(&dir.scene(
        r#"export const meta = { width: 1280, height: 360, fps: 30, duration: 4 }
           export default ({ t }: { t: number }) => (
             <div class="size-full bg-black text-white text-5xl">
               {t < 2 && <div />}
               <p class="absolute left-10 top-10">Title</p>
               <p class="absolute left-10 top-10">A long subtitle over it</p>
               {t >= 3 && <p class="absolute left-[400px] top-10">Badge</p>}
             </div>
           )"#,
    ));
    let items = report["items"].as_array().unwrap();
    let told: Vec<_> = (items.iter())
        .map(|i| (i["text"].as_str().unwrap(), i["message"].as_str().unwrap().contains("Badge")))
        .collect();
    assert_eq!(told, [("Title", false), ("A long subtitle over it", true)], "{report:#}");
}

#[test]
fn check_points_at_the_jsx_of_each_element() {
    let dir = TempDir::new("sources");
    let row = r#"import { splitWords } from "gve"
export const Row = ({ text }: { text: string }) => (
  <div class="text-slate-900">{splitWords(text)}</div>
)"#;
    fs::write(dir.0.join("Row.tsx"), row).unwrap();
    let scene = dir.scene(
        r#"import { Series } from "gve"
import { TitleCard } from "gve/kit"
import { Row } from "./Row"
export const meta = { width: 1280, height: 720, fps: 30, duration: 2 }
const items = [{ id: "a" }, { id: "b" }]
export default () => (
  <div class="size-full bg-slate-900">
    <Row text="In a file of its own" />
    {items.map((item) => <p {...item} key={item.id} class="text-slate-900">Item</p>)}
    <Series>
      <Series.Sequence duration={2} class="text-hugest">
        <TitleCard title="From the kit" titleClass="text-slate-900" />
      </Series.Sequence>
    </Series>
  </div>
)"#,
    );
    let (report, _) = check(&scene);
    let found: Vec<_> = report["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            let source = Path::new(item["source"].as_str().unwrap());
            let file = source.file_name().unwrap().to_str().unwrap();
            (file, item["at"].as_str().unwrap())
        })
        .collect();
    assert_eq!(
        found,
        [
            ("scene.tsx:11:7", "div[0] > sequence[3]"),
            ("scene.tsx:9:26", "#a > text[0]"),
            ("scene.tsx:9:26", "#b > text[0]"),
            ("Row.tsx:3:3", "div[0] > div[0] > text[0]"),
            // A library component's own elements: where the scene uses it.
            (
                "scene.tsx:12:9",
                "div[0] > sequence[3] > div[0] > div[0] > text[0]"
            ),
        ],
        "{report:#}"
    );
    let output = gve(&["check", &scene]);
    let text = String::from_utf8(output.stdout).unwrap();
    let line = format!("warning[contrast] t=0.00s {scene}:9:26 #a > text[0] \"Item\"\n");
    assert!(text.contains(&line), "{text}");
}

#[test]
fn check_names_the_missing_import_of_a_gve_export() {
    let dir = TempDir::new("missing-import");
    let generic = "fix the line it points at";
    for (code, fix) in [
        (
            "export default () => <Sequence duration={1}><div /></Sequence>",
            r#"if you mean gve's, import it: import { Sequence } from "gve""#,
        ),
        (
            "const v = spring({ t: 1 }); export default () => <div />",
            r#"if you mean gve's, import it: import { spring } from "gve""#,
        ),
        (
            "export default () => <LineChart data={[]} />",
            r#"if you mean gve's, import it: import { LineChart } from "gve/kit""#,
        ),
        (
            "export default () => <Write tex=\"x\" />",
            r#"if you mean gve's, import it: import { Write } from "gve/math""#,
        ),
        ("export default () => <Missing />", generic),
        // Exported by `gve/jsx-runtime`, for GVE itself.
        ("shift(); export default () => <div />", generic),
        // Exported by `gve`, but only as a type.
        ("export default () => <SequenceProps />", generic),
    ] {
        let (report, _) = check(&dir.scene(&format!(
            "export const meta = {{ width: 320, height: 180, fps: 30, duration: 1 }}\n{code}"
        )));
        assert_eq!(report["items"][0]["fix"], fix, "{code}: {report:#}");
    }
}

#[test]
fn sheet_labels_tiles_with_their_sequences_and_rejects_times_past_the_end() {
    let dir = TempDir::new("sheet");
    let scene = dir.scene(
        r#"import { Sequence } from "gve"
           export const meta = { width: 320, height: 180, fps: 30, duration: 4 }
           export default () => (
             <div class="size-full">
               Intro
               <Sequence name="First" duration={2}><div>One</div></Sequence>
               <Sequence name="Second" from={2}><div>Two</div></Sequence>
             </div>
           )"#,
    );
    let out = dir.0.join("sheet.png");
    let out = out.to_str().unwrap();
    let output = gve(&["sheet", &scene, "--at", "0,3", "-o", out, "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let sheet: Value = serde_json::from_slice(&output.stdout).unwrap();
    let labels: Vec<_> = sheet["tiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tile| tile["sequences"].clone())
        .collect();
    assert_eq!(
        labels,
        [serde_json::json!(["First"]), serde_json::json!(["Second"])]
    );
    assert!(Path::new(out).is_file());
    assert!(
        !gve(&["sheet", &scene, "--at", "4", "-o", out])
            .status
            .success()
    );

    // A tile that throws, or can't be drawn, is an error tile: the sheet is still written, the
    // tile reports its error and the command fails.
    let broken = dir.scene(
        r#"export const meta = { width: 320, height: 180, fps: 30, duration: 4 }
           const items: { name: string }[] = []
           export default ({ t }: { t: number }) => (
             <div class="size-full bg-slate-900 text-white">
               {t > 3.5 ? <video src="missing.mp4" class="size-full" /> : t > 0.5 ? items[0].name : "ok"}
             </div>
           )"#,
    );
    let broken_out = dir.0.join("broken-sheet.png");
    let broken_out = broken_out.to_str().unwrap();
    let output = gve(&[
        "sheet", &broken, "--at", "0,1,3.8", "-o", broken_out, "--json",
    ]);
    assert!(!output.status.success());
    assert!(Path::new(broken_out).is_file());
    let sheet: Value = serde_json::from_slice(&output.stdout).unwrap();
    let tiles = sheet["tiles"].as_array().unwrap();
    assert_eq!(tiles[0], serde_json::json!({ "t": 0.0, "sequences": [] }));
    let error = |i: usize, key: &str| tiles[i]["error"][key].to_string();
    assert!(error(1, "at").contains("scene.tsx:5:"), "{sheet}");
    assert!(error(1, "message").contains("TypeError"), "{sheet}");
    assert!(error(2, "message").contains("missing.mp4"), "{sheet}");
}

#[test]
fn frame_and_inspect_reject_a_time_past_the_end() {
    let dir = TempDir::new("past-the-end");
    let scene = dir.scene(
        r#"export const meta = { width: 320, height: 180, fps: 30, duration: 1 }
           export default () => <div class="size-full" />"#,
    );
    let out = dir.0.join("past.png");
    // The end itself is already outside: the last frame is just before it.
    for args in [
        &["frame", &scene, "--t", "1", "-o", out.to_str().unwrap()][..],
        &["inspect", &scene, "--t", "1"],
    ] {
        let output = gve(args);
        assert!(!output.status.success(), "{args:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("--t 1s is past the end: the video is 1s long"),
            "{args:?}: {stderr}"
        );
    }
    assert!(!out.exists());
}

#[test]
fn inspect_reports_boxes_after_transforms() {
    // A 100×100 box at (100, 100), moved 50 px right and turned 45°: its painted bounds are a
    // 141×141 square around the moved center (200, 150).
    let dir = TempDir::new("inspect");
    let scene = dir.scene(
        r#"export const meta = { width: 400, height: 300, fps: 30, duration: 1 }
           export default () => (
             <div class="size-full">
               <div id="box" class="absolute left-[100px] top-[100px] size-[100px]" style={{ x: 50, rotate: 45 }} />
             </div>
           )"#,
    );
    let output = gve(&["inspect", &scene, "--t", "0", "--json"]);
    assert!(output.status.success());
    let laid: Value = serde_json::from_slice(&output.stdout).unwrap();
    let b = &laid["boxes"][0]["children"][0];
    assert_eq!(b["path"], "#box");
    let [x, y, w, h] = ["x", "y", "w", "h"].map(|k| b[k].as_f64().unwrap());
    let diagonal = 100. * 2f64.sqrt();
    for (got, want) in [
        (x, 200. - diagonal / 2.),
        (y, 150. - diagonal / 2.),
        (w, diagonal),
        (h, diagonal),
    ] {
        assert!((got - want).abs() < 0.2, "{b:#}");
    }
}

#[test]
fn check_reads_contrast_in_paint_order() {
    // White text on a white page, but over a black card listed after it.
    let dir = TempDir::new("paint-order");
    let scene = dir.scene(
        r#"export const meta = { width: 400, height: 300, fps: 30, duration: 1 }
           export default () => (
             <div class="relative size-full bg-white">
               <p class="absolute left-10 top-10 z-10 text-4xl text-white">Title</p>
               <div class="absolute inset-0 bg-black" />
             </div>
           )"#,
    );
    let (report, _) = check(&scene);
    assert_eq!(report["items"], json!([]), "{report:#}");
}

#[test]
fn pre_line_and_pre_wrap_text_breaks_at_authored_newlines() {
    // 50px rows; the final newline starts no empty row.
    let dir = TempDir::new("whitespace");
    for (class, text, rows) in [
        ("", r"Build\n  faster\n", 1.),
        ("whitespace-pre-line", r"Build\n  faster\n", 2.),
        ("whitespace-pre-wrap", r"Build\n  faster\n", 2.),
        // A last row of only spaces is still a row.
        ("whitespace-pre-wrap", r"Build\n  ", 2.),
    ] {
        let scene = dir.scene(&format!(
            r#"export const meta = {{ width: 400, height: 300, fps: 30, duration: 1 }}
               export default () => (
                 <div class="size-full">
                   <h1 id="title" class="text-[40px] leading-[50px] {class}">{{"{text}"}}</h1>
                 </div>
               )"#
        ));
        let output = gve(&["inspect", &scene, "--t", "0", "--json"]);
        assert!(output.status.success(), "{class}");
        let laid: Value = serde_json::from_slice(&output.stdout).unwrap();
        let title = &laid["boxes"][0]["children"][0];
        assert_eq!(title["path"], "#title", "{class}");
        assert_eq!(title["h"].as_f64(), Some(50. * rows), "{class}");
    }
}

#[test]
fn grid_track_lists_size_their_tracks() {
    // A 1000×300 grid; each child: its class, then its start and size along the grid's axis.
    let cases: &[(&str, &[(&str, f64, f64)])] = &[
        ("grid-cols-[320px_1fr]", &[("", 0., 320.), ("", 320., 680.)]),
        (
            "grid-cols-[25%_1fr_2fr]",
            &[("", 0., 250.), ("", 250., 250.), ("", 500., 500.)],
        ),
        (
            "grid-cols-[auto_1fr]",
            &[("w-[100px]", 0., 100.), ("", 100., 900.)],
        ),
        ("grid-rows-[100px_1fr]", &[("", 0., 100.), ("", 100., 200.)]),
    ];
    let dir = TempDir::new("grid");
    for (grid, want) in cases {
        let children: String = want
            .iter()
            .map(|(class, ..)| format!(r#"<div class="{class}" />"#))
            .collect();
        let scene = dir.scene(&format!(
            r#"export const meta = {{ width: 1000, height: 300, fps: 30, duration: 1 }}
               export default () => <div class="grid size-full {grid}">{children}</div>"#
        ));
        let output = gve(&["inspect", &scene, "--t", "0", "--json"]);
        assert!(output.status.success(), "{grid}");
        let laid: Value = serde_json::from_slice(&output.stdout).unwrap();
        let [at, size] = if grid.starts_with("grid-cols") {
            ["x", "w"]
        } else {
            ["y", "h"]
        };
        let got: Vec<(f64, f64)> = laid["boxes"][0]["children"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| (b[at].as_f64().unwrap(), b[size].as_f64().unwrap()))
            .collect();
        let want: Vec<(f64, f64)> = want.iter().map(|&(_, a, s)| (a, s)).collect();
        assert_eq!(got, want, "{grid}");
    }
}

#[test]
fn media_sized_on_both_axes_keeps_that_size_in_a_parent_as_wide_as_it() {
    // A 100×50 image and clip, `size-[100px]` in a 100 px parent: the parent's width caps
    // theirs (`max-width: 100%`), which must not also cap the set height through the ratio.
    let dir = TempDir::new("media-size");
    fs::write(
        dir.0.join("wide.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect width="100" height="50"/></svg>"#,
    )
    .unwrap();
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=red:s=100x50:r=30:d=1",
        ])
        .args(["-c:v", "libx264", dir.0.join("wide.mp4").to_str().unwrap()])
        .status()
        .unwrap();
    assert!(status.success());
    let scene = dir.scene(
        r#"export const meta = { width: 400, height: 300, fps: 30, duration: 1 }
           export default () => (
             <div class="w-[100px]">
               <img src="wide.svg" class="size-[100px]" />
               <video src="wide.mp4" class="size-[100px] object-cover" />
             </div>
           )"#,
    );
    let output = gve(&["inspect", &scene, "--t", "0", "--json"]);
    assert!(output.status.success());
    let laid: Value = serde_json::from_slice(&output.stdout).unwrap();
    let media = laid["boxes"][0]["children"].as_array().unwrap();
    assert_eq!(media.len(), 2, "{laid:#}");
    for m in media {
        let size = ["w", "h"].map(|k| m[k].as_f64().unwrap());
        assert_eq!(size, [100., 100.], "{m:#}");
    }
}

#[test]
fn check_lists_open_notes_and_warns_once_on_a_broken_notes_file() {
    let dir = TempDir::new("notes");
    let scene = dir.scene(
        r#"export const meta = { width: 640, height: 360, fps: 30, duration: 1 }
           export default () => <div class="size-full bg-slate-950" />"#,
    );
    let notes = dir.0.join("scene.notes.json");
    fs::write(
        &notes,
        r##"{ "notes": [
            { "id": "n1", "t": 0.5, "until": 0.8, "x": 10, "y": 20, "element": "#title",
              "note": "too late" },
            { "id": "n2", "t": 0.2, "x": 30, "y": 40, "note": "fixed", "status": "done",
              "reply": "moved it" }
        ] }"##,
    )
    .unwrap();
    let (report, ok) = check(&scene);
    assert!(ok, "{report:#}");
    let items = report["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{report:#}");
    let note = &items[0];
    let got = ["kind", "id", "at", "message"].map(|key| note[key].as_str());
    assert_eq!(
        got,
        [Some("note"), Some("n1"), Some("#title"), Some("too late")],
        "{report:#}"
    );
    let range = ["t", "until"].map(|key| note[key].as_f64());
    assert_eq!(range, [Some(0.5), Some(0.8)], "{report:#}");

    fs::write(&notes, "{ \"notes\": [ { \"id\": ").unwrap();
    let (report, ok) = check(&scene);
    assert!(ok, "{report:#}");
    let items = report["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{report:#}");
    assert_eq!(items[0]["severity"], "warning", "{report:#}");
    assert_eq!(items[0]["kind"], "notes-file", "{report:#}");
}

#[test]
fn new_projects_check_clean() {
    let dir = TempDir::new("new");
    for template in ["blank", "explainer", "data-story", "math"] {
        let project = dir.0.join(template);
        let project = project.to_str().unwrap();
        let output = gve(&["new", project, "--template", template]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        for file in ["scene.tsx", "AGENTS.md", "REFERENCE.md", "gve.d.ts", "tsconfig.json"] {
            assert!(
                Path::new(project).join(file).is_file(),
                "{template}: {file}"
            );
        }
        let (report, ok) = check(&format!("{project}/scene.tsx"));
        // `slow` is measured in real time, so a busy machine reports it.
        let clean = (report["items"].as_array().unwrap().iter()).all(|item| item["kind"] == "slow");
        assert!(ok && clean, "{template}: {report:#}");
    }
    // A folder with files in it is left alone.
    assert!(
        !gve(&["new", dir.0.join("blank").to_str().unwrap()])
            .status
            .success()
    );
}

#[test]
fn new_without_a_folder_uses_the_current_one_only_if_empty() {
    let dir = TempDir::new("new-here");
    let new_here = || {
        Command::new(env!("CARGO_BIN_EXE_gve"))
            .arg("new")
            .current_dir(&dir.0)
            .output()
            .unwrap()
    };
    let output = new_here();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let scene = dir.0.join("scene.tsx");
    assert!(scene.is_file() && dir.0.join("AGENTS.md").is_file());

    fs::write(&scene, "my edits").unwrap();
    let output = new_here();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("isn't empty"));
    assert_eq!(fs::read_to_string(&scene).unwrap(), "my edits");
}

#[test]
fn new_rejects_an_empty_folder_name_and_writes_nothing() {
    let dir = TempDir::new("new-empty-name");
    let scene = dir.0.join("scene.tsx");
    fs::write(&scene, "my edits").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gve"))
        .args(["new", ""])
        .current_dir(&dir.0)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("the folder name is empty"), "{stderr}");
    assert_eq!(fs::read_to_string(&scene).unwrap(), "my edits");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn help_prints_usage_and_exits_zero_but_unknown_commands_fail() {
    for (args, shows) in [
        (&["--help"][..], "gve studio"),
        (&["-h"], "gve studio"),
        (&["help"], "gve studio"),
        (&["render", "--help"], "--quality"),
        (&["help", "sheet"], "--cols"),
    ] {
        let output = gve(args);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{args:?}");
        assert!(
            stdout.starts_with("usage:") && stdout.contains(shows),
            "{args:?}: {stdout}"
        );
    }
    for args in [&["nosuch"][..], &["nosuch", "--help"], &["help", "nosuch"]] {
        let output = gve(args);
        assert!(!output.status.success(), "{args:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("unknown command 'nosuch'"));
    }
}

#[test]
fn command_help_lists_exactly_that_commands_flags() {
    let commands: &[(&str, &[&str])] = &[
        ("new", &["--template", "--json"]),
        ("types", &["-o", "--json"]),
        ("check", &["--json"]),
        (
            "frame",
            &[
                "--t",
                "-o",
                "--scale",
                "--transparent",
                "--motion-blur",
                "--shutter",
                "--json",
            ],
        ),
        (
            "sheet",
            &["--every", "--at", "--cols", "--width", "-o", "--json"],
        ),
        ("inspect", &["--t", "--json"]),
        (
            "render",
            &[
                "-o",
                "--range",
                "--quality",
                "--preset",
                "--encoder",
                "--format",
                "--motion-blur",
                "--shutter",
                "--json",
            ],
        ),
        ("probe", &["--json"]),
        ("studio", &["--at"]),
    ];
    for (command, flags) in commands {
        let output = gve(&["help", command]);
        assert!(output.status.success(), "{command}");
        assert_eq!(
            output.stdout,
            gve(&[command, "--help"]).stdout,
            "{command}: both forms print the same"
        );
        let help = String::from_utf8(output.stdout).unwrap();
        let described: Vec<_> = help
            .lines()
            .filter_map(|l| l.trim_start().split_once(' '))
            .map(|(flag, _)| flag)
            .filter(|flag| flag.starts_with('-'))
            .collect();
        assert_eq!(described, *flags, "{help}");
        // Nor do the usage lines and notes mention another command's flags.
        for word in help.split(|c: char| c.is_whitespace() || "[]|".contains(c)) {
            assert!(
                !word.starts_with('-') || flags.contains(&word),
                "{word} in {help}"
            );
        }
        // The command takes each flag: alone it fails for want of a value or a scene.
        for flag in flags.iter().filter(|f| **f != "--json") {
            let error = String::from_utf8(gve(&[command, flag]).stderr).unwrap();
            assert!(
                error.contains("needs a value") || error.contains("missing a scene"),
                "{error}"
            );
        }
    }
}

#[test]
fn render_preset_sets_x264s_preset_and_rejects_unknown_ones() {
    let dir = TempDir::new("preset");
    let scene = dir.scene(
        r#"export const meta = { width: 64, height: 64, fps: 30, duration: 0.1 }
           export default () => <div class="size-full bg-sky-500" />"#,
    );
    let out = dir.0.join("out.mp4");
    let out = out.to_str().unwrap();
    let output = gve(&[
        "render",
        &scene,
        "-o",
        out,
        "--quality",
        "high",
        "--preset",
        "veryslow",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // x264 writes its settings into the stream: veryslow searches with subme=10 (fast: 6).
    let mp4 = fs::read(out).unwrap();
    assert!(mp4.windows(9).any(|w| w == b"subme=10 "));

    for (args, error) in [
        (&["--preset", "turbo"][..], "invalid preset 'turbo'"),
        (
            &["--preset", "slow", "--format", "gif"],
            "--preset is for mp4",
        ),
    ] {
        let output = gve(&[&["render", &scene, "-o", out][..], args].concat());
        assert!(!output.status.success(), "{args:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(error),
            "{args:?}"
        );
    }
}

#[test]
fn render_encoder_gpu_works_without_one_and_rejects_x264_settings() {
    let dir = TempDir::new("encoder");
    let scene = dir.scene(
        r#"export const meta = { width: 256, height: 144, fps: 30, duration: 0.1 }
           export default () => <div class="size-full bg-sky-500" />"#,
    );
    let out = dir.0.join("out.mp4");
    let out = out.to_str().unwrap();
    for (args, error) in [
        (&["--encoder", "gpu"][..], None),
        (&["--encoder", "cpu"], None),
        (&["--encoder", "fast"], Some("invalid encoder 'fast'")),
        (
            &["--encoder", "gpu", "--preset", "slow"],
            Some("can't take --preset"),
        ),
        (
            &["--encoder", "gpu", "--format", "gif"],
            Some("--encoder is for mp4"),
        ),
    ] {
        let _ = fs::remove_file(out);
        let output = gve(&[&["render", &scene, "-o", out][..], args].concat());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.success(), error.is_none(), "{args:?}: {stderr}");
        assert_eq!(Path::new(out).exists(), error.is_none(), "{args:?}");
        assert!(stderr.contains(error.unwrap_or_default()), "{args:?}: {stderr}");
    }
}

#[test]
fn render_json_counts_svg_cache_hits() {
    let dir = TempDir::new("svg-stats");
    fs::write(
        dir.0.join("a.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8" /></svg>"#,
    )
    .unwrap();
    // 30 frames of a static SVG, an SVG file and an SVG rewritten every frame.
    let scene = dir.scene(
        r#"import { useFrame } from "gve"
           export const meta = { width: 64, height: 48, fps: 30, duration: 1 }
           export default () => <div class="flex size-full">
             <svg class="size-8" viewBox="0 0 8 8"><rect width="8" height="8" fill="red" /></svg>
             <img src="a.svg" class="size-8" />
             <svg class="size-8" viewBox="0 0 8 8"><rect width={useFrame() / 4 + 1} height="8" /></svg>
           </div>"#,
    );
    let out = dir.0.join("out.mp4");
    // Rasters, so the counts don't depend on the GPU (hardware GPUs draw these as paths).
    let output = Command::new(env!("CARGO_BIN_EXE_gve"))
        .env("GVE_SVG_GPU", "0")
        .args(["render", &scene, "-o", out.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        (&json["width"], &json["height"], &json["frames"]),
        (&json!(64), &json!(48), &json!(30))
    );
    let svg = &json["svg"];
    assert_eq!((&svg["lookups"], &svg["parses"]), (&json!(90), &json!(32)));
    assert_eq!((&svg["raster_lookups"], &svg["rasters"]), (&json!(90), &json!(32)));
    assert!(json["ms_per_frame"]["svg_rasterize"].as_f64().unwrap() > 0.);
    #[cfg(unix)]
    assert!(json["peak_rss_mb"].as_u64().unwrap() > 0);
}

#[test]
fn a_moved_or_faded_svg_draws_the_same_pixels_in_cells_as_in_one_piece() {
    // Rounded corners too small to show keep an SVG's raster in one piece. Centered in a box 1px
    // wider, it starts half a pixel in, so rounding before the move lands it 1px off.
    let draw = |class: &str, opacity: f32| {
        let dir = TempDir::new(&format!("svg-cells{}", class.len()));
        let scene = dir.scene(&format!(
            r#"export const meta = {{ width: 400, height: 300, fps: 30, duration: 1 }}
               export default () => <div class="size-full bg-black">
                 <svg viewBox="0 0 300 200" class="absolute left-[10px] top-[20px] w-[301px] h-[200px] {class}"
                   style={{{{ x: 0.3, y: 7.4, opacity: {opacity} }}}}>
                   <circle cx="130" cy="90" r="60.5" fill="orange" fill-opacity="0.7" />
                   <path d="M5 190L290 12" stroke="white" stroke-width="3" />
                 </svg>
               </div>"#
        ));
        let out = dir.0.join("frame.png");
        let output = Command::new(env!("CARGO_BIN_EXE_gve"))
            .env("GVE_SVG_GPU", "0")
            .args(["frame", &scene, "--t", "0", "-o", out.to_str().unwrap()])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && !stderr.contains("warning:"),
            "{stderr}"
        );
        image::open(out).unwrap().into_rgba8()
    };
    for opacity in [1., 0.45] {
        let in_one_piece = draw("rounded-[0.001px]", opacity);
        assert!(draw("", opacity) == in_one_piece, "at opacity {opacity}");
    }
}

#[test]
fn svgs_that_differ_only_in_their_view_box_draw_at_their_own_scale() {
    let dir = TempDir::new("svg-view-box");
    // The faded square fills the first SVG and a quarter of the second.
    let scene = dir.scene(
        r#"export const meta = { width: 200, height: 100, fps: 30, duration: 1 }
           const Mark = ({ side, left }: { side: number; left: number }) =>
             <svg viewBox={`0 0 ${side} ${side}`} class="absolute top-0 size-[100px]" style={{ left }}>
               <g opacity={0.5}><rect width="24" height="24" fill="white" /><rect width="9" height="9" fill="white" /></g>
               <circle cx="4" cy="4" r="2" fill="red" />
             </svg>
           export default () => <div class="size-full bg-black"><Mark side={24} left={0} /><Mark side={48} left={100} /></div>"#,
    );
    let out = dir.0.join("frame.png");
    // SVGs as rasters, and as GPU paths.
    for svg_gpu in ["0", "1"] {
        let output = Command::new(env!("CARGO_BIN_EXE_gve"))
            .env("GVE_SVG_GPU", svg_gpu)
            .args(["frame", &scene, "--t", "0", "-o", out.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let frame = image::open(&out).unwrap().into_rgb8();
        let lit = [80, 130, 180].map(|x| frame.get_pixel(x, x % 100)[0] > 60);
        assert_eq!(lit, [true, true, false], "GVE_SVG_GPU={svg_gpu}");
    }
}

#[test]
fn an_inline_svgs_attributes_size_it_where_no_class_does() {
    let dir = TempDir::new("svg-attributes");
    // Each in a 200px wide box: the wrapper's classes, the SVG's attributes, and its size.
    let cases = [
        ("", r#"width="400" height="100""#, [400., 100.]),
        ("flex", r#"width="400" height="100" preserveAspectRatio="none""#, [400., 100.]),
        ("flex", r#"width="400" height="100" preserveAspectRatio="none" class="shrink""#, [200., 100.]),
        ("flex", r#"width="400" height="100" class="shrink""#, [200., 100.]),
        ("flex", r#"width="400" height="100" class="min-w-0""#, [200., 100.]),
        ("", r#"width="400""#, [400., 200.]),
        ("", r#"width="400" height="100" class="w-[50px]""#, [50., 100.]),
        ("", r#"width="400" height="100" style={{ height: 50 }}"#, [400., 50.]),
        ("", r#"width="400" height="200" class="w-full h-auto""#, [200., 100.]),
        ("", r#"width="400" height="100" preserveAspectRatio="none" class="w-full h-auto""#, [200., 50.]),
        ("", r#"width="400" height="100" preserveAspectRatio="xMidYMid slice" class="w-full h-auto""#, [200., 50.]),
        ("", r#"width="400" height="auto" class="w-[100px]""#, [100., 50.]),
        ("", r#"width="50%" height="80""#, [100., 80.]),
        ("", "", [200., 100.]),
    ];
    let svgs: String = (cases.iter())
        .map(|(wrapper, svg, _)| {
            format!(r#"<div class="w-[200px] overflow-hidden {wrapper}"><svg viewBox="0 0 40 20" {svg} /></div>"#)
        })
        .collect();
    let scene = dir.scene(&format!(
        r#"export const meta = {{ width: 400, height: 1200, fps: 30, duration: 1 }}
           export default () => <div class="size-full">{svgs}</div>"#
    ));
    let output = gve(&["inspect", &scene, "--t", "0", "--json"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let laid: Value = serde_json::from_slice(&output.stdout).unwrap();
    for (i, (wrapper, svg, expected)) in cases.iter().enumerate() {
        let laid = &laid["boxes"][0]["children"][i]["children"][0];
        let size = ["w", "h"].map(|k| laid[k].as_f64().unwrap());
        assert_eq!(size, *expected, "<svg {svg}> in \"{wrapper}\"");
    }
}

#[test]
fn an_inline_svg_fits_its_box_by_preserve_aspect_ratio() {
    let dir = TempDir::new("svg-aspect-ratio");
    // A red square with a green left and a blue right edge in a 40×80 box, and what shows across
    // the box's middle (from 5px before it to 5px after) and at its top and bottom.
    let cases = [
        ("", ".GRB. .."),
        ("none", ".GRB. RR"),
        ("xMidYMid slice", ".RRR. RR"),
        ("xMinYMid slice", ".GRR. RR"),
        ("xMaxYMid slice", ".RRB. RR"),
        ("xMidYMin meet", "..... R."),
    ];
    let sizes = [
        r#"class="w-[40px] h-[80px]""#,
        r#"width="40" height="80""#,
        r#"width="100%" height="80""#,
        r#"width="80" height="40" class="w-[40px] h-[80px]""#,
    ];
    let mut svgs = String::new();
    for (row, size) in sizes.iter().enumerate() {
        for (column, (fit, _)) in cases.iter().enumerate() {
            let (left, top) = (column * 60 + 10, row * 100 + 10);
            svgs += &format!(
                r#"<div class="absolute w-[40px] left-[{left}px] top-[{top}px]">
                     <svg viewBox="0 0 20 20" preserveAspectRatio="{fit}" {size}>
                       <rect width="20" height="20" fill="red" />
                       <rect width="4" height="20" fill="lime" />
                       <rect x="16" width="4" height="20" fill="blue" />
                     </svg>
                   </div>"#
            );
        }
    }
    let scene = dir.scene(&format!(
        r#"export const meta = {{ width: 370, height: 400, fps: 30, duration: 1 }}
           export default () => <div class="size-full bg-black">{svgs}</div>"#
    ));
    let out = dir.0.join("frame.png");
    // SVGs as rasters, and as GPU paths.
    for svg_gpu in ["0", "1"] {
        let output = Command::new(env!("CARGO_BIN_EXE_gve"))
            .env("GVE_SVG_GPU", svg_gpu)
            .args(["frame", &scene, "--t", "0", "-o", out.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let frame = image::open(&out).unwrap().into_rgb8();
        for (row, size) in sizes.iter().enumerate() {
            for (column, (fit, expected)) in cases.iter().enumerate() {
                let (left, top) = (column as u32 * 60 + 10, row as u32 * 100 + 10);
                let at = |x: u32, y: u32| match frame.get_pixel(left + x - 5, top + y).0 {
                    [255, 0, 0] => 'R',
                    [0, 255, 0] => 'G',
                    [0, 0, 255] => 'B',
                    [0, 0, 0] => '.',
                    _ => '?',
                };
                let across: String = [0, 7, 25, 43, 50].map(|x| at(x, 45)).iter().collect();
                let shows = format!("{across} {}{}", at(25, 2), at(25, 77));
                assert_eq!(shows, *expected, "\"{fit}\", {size}, GVE_SVG_GPU={svg_gpu}");
            }
        }
    }
}

#[test]
fn an_inline_svg_draws_the_colors_style_takes() {
    let dir = TempDir::new("svg-colors");
    // Chromium's pixels, over black.
    const BLUE: [u8; 3] = [0, 106, 175];
    const HALF: [u8; 3] = [0, 53, 87];
    let cases = [
        (r#"fill="oklch(50% 0.15 240)""#, BLUE),
        (r#"style={{ fill: "oklch(50% 0.15 240)" }}"#, BLUE),
        (r#"style="opacity: 1; fill: oklch(50% 0.15 240) !important""#, BLUE),
        (r#"fill="none" stroke="oklch(50% 0.15 240)" strokeWidth={40}"#, BLUE),
        (r#"fill="currentColor" color="oklch(50% 0.15 240)""#, BLUE),
        (r#"fill="url(#stops)""#, BLUE),
        (r#"fill="url(#missing) oklch(50% 0.15 240)""#, BLUE),
        (r##"style={{ fill: 'url("#missing") oklch(50% 0.15 240)' }}"##, BLUE),
        (r#"filter="url(#flood)""#, BLUE),
        (r#"fill="oklch(50% 0.15 240 / 0.5)""#, HALF),
        (r#"fill="oklch(50% 0.15 240)" fillOpacity={0.5}"#, HALF),
        (r#"fill="oklch(50% 0.15 240 / 0.5)" opacity={0.5}"#, [0, 27, 44]),
        (r#"fill="rgb(255 0 0 / 50%)""#, [128, 0, 0]),
        (r#"fill="hsl(200 50 50)""#, [64, 149, 191]),
    ];
    let shapes: String = (cases.iter().enumerate())
        .map(|(i, (color, _))| format!(r#"<rect x={{{}}} width="20" height="20" {color} />"#, i * 20))
        .collect();
    let scene = dir.scene(&format!(
        r##"export const meta = {{ width: 280, height: 20, fps: 30, duration: 1 }}
           export default () => <div class="size-full bg-black"><svg viewBox="0 0 280 20" class="size-full">
             <linearGradient id="stops"><stop stopColor="oklch(50% 0.15 240)" /><stop offset="1" stopColor="oklch(50% 0.15 240)" /></linearGradient>
             <filter id="flood" x="0" y="0" width="1" height="1" colorInterpolationFilters="sRGB"><feFlood floodColor="oklch(50% 0.15 240)" /></filter>
             {shapes}
           </svg></div>"##
    ));
    let (report, _) = check(&scene);
    assert_eq!(report["items"], json!([]), "{report:#}");
    let out = dir.0.join("frame.png");
    // SVGs as rasters, and as GPU paths.
    for svg_gpu in ["0", "1"] {
        let output = Command::new(env!("CARGO_BIN_EXE_gve"))
            .env("GVE_SVG_GPU", svg_gpu)
            .args(["frame", &scene, "--t", "0", "-o", out.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let frame = image::open(&out).unwrap().into_rgb8();
        for (i, (color, expected)) in cases.iter().enumerate() {
            let drawn = frame.get_pixel(i as u32 * 20 + 10, 10).0;
            let near = drawn.iter().zip(expected).all(|(a, b)| a.abs_diff(*b) <= 2);
            assert!(near, "{color}: {drawn:?}, not {expected:?} (GVE_SVG_GPU={svg_gpu})");
        }
    }
}

#[test]
fn check_warns_about_colors_an_inline_svg_cant_draw() {
    let dir = TempDir::new("svg-unknown-colors");
    let scene = dir.scene(
        r##"export const meta = { width: 100, height: 100, fps: 30, duration: 1 }
           export default ({ t }: { t: number }) => <svg id="mark" viewBox="0 0 20 20" class="size-full">
             <defs><linearGradient id="g"><stop stopColor="HotPink" /></linearGradient></defs>
             <g fill="none" stroke="currentColor" color="hwb(200 10% 10%)" style={{ fill: 'url("#g") red' }}>
               <path d="M0 0H9" fill="inherit" stroke="context-stroke" style="fill:initial; stroke:/* a */red" />
               <circle r="3" stroke="" fill="url(#g) none"><animate attributeName="r" to="5" fill="freeze" /></circle>
             </g>
             <text>{'fill="nope"'}</text>
             <path d="M0 0H9" stroke={`oklhc(50% ${t} 240)`} />
             <rect width="9" height="9" style={{ fill: "var(--brand)" }} />
           </svg>"##,
    );
    let (report, _) = check(&scene);
    let expected = "expected a color: #rrggbb, rgb(), hsl(), oklch() or a palette name like red-500";
    let items: Vec<_> = (report["items"].as_array().unwrap().iter())
        .map(|i| (i["kind"].as_str().unwrap(), i["at"].as_str().unwrap(), i["message"].as_str().unwrap()))
        .collect();
    assert_eq!(
        items,
        [
            ("style", "#mark", &*format!("<path> stroke: oklhc(50% 0 240): {expected}")),
            ("style", "#mark", &*format!("<rect> fill: var(--brand): {expected}")),
        ]
    );
}

#[test]
fn an_inline_svg_without_a_view_box_draws_at_its_own_scale() {
    let dir = TempDir::new("svg-no-view-box");
    let scene = |attributes: &str| {
        dir.scene(&format!(
            r#"export const meta = {{ width: 200, height: 150, fps: 30, duration: 1 }}
               export default () => <div class="relative size-full bg-black">
                 <svg {attributes}><circle cx="30" cy="30" r="20" fill="red" /></svg>
               </div>"#
        ))
    };
    let out = dir.0.join("frame.png");
    for svg_gpu in ["0", "1"] {
        // Without one of its sizes, it's CSS's 300×150.
        for (attributes, expected) in [
            (r#"width="100%" height="100%""#, [200., 150.]),
            (r#"width="100%" height="100""#, [200., 100.]),
            (r#"width="100%""#, [200., 150.]),
            (r#"width="180""#, [180., 150.]),
            (r#"height="80""#, [300., 80.]),
            (r#"width="100%" height="100%" class="absolute inset-0""#, [200., 150.]),
        ] {
            let output = gve(&["inspect", &scene(attributes), "--t", "0", "--json"]);
            let laid: Value = serde_json::from_slice(&output.stdout).unwrap();
            let size = ["w", "h"].map(|k| laid["boxes"][0]["children"][0][k].as_f64().unwrap());
            assert_eq!(size, expected, "{attributes}");

            let output = Command::new(env!("CARGO_BIN_EXE_gve"))
                .env("GVE_SVG_GPU", svg_gpu)
                .args(["frame", &scene(attributes), "--t", "0", "-o", out.to_str().unwrap()])
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            let frame = image::open(&out).unwrap().into_rgb8();
            let red = |x: u32| frame.get_pixel(x, 30)[0] > 128;
            let circle = [5, 15, 45, 55].map(red);
            assert_eq!(circle, [false, true, true, false], "{attributes}, GVE_SVG_GPU={svg_gpu}");
        }
    }
}

#[test]
fn slow_movement_shows_every_step_between_two_pixels() {
    let dir = TempDir::new("slow-movement");
    image::RgbaImage::from_pixel(40, 20, image::Rgba([255; 4]))
        .save(dir.0.join("white.png"))
        .unwrap();
    // White, 40px apart, moving down by a tenth of a pixel per frame.
    let scene = dir.scene(
        r#"export const meta = { width: 320, height: 60, fps: 10, duration: 1.1 }
           const at = "absolute top-[20px] w-[30px] h-[20px]"
           export default ({ t }: { t: number }) => <div class="size-full bg-black">
             <div class={`${at} left-[0px] bg-white`} style={{ y: t }} />
             <div class={`${at} left-[40px] bg-white rounded-lg`} style={{ y: t }} />
             <div class={`${at} left-[80px] border-4 border-white`} style={{ y: t }} />
             <div class={`${at} left-[120px]`} style={{ y: t }}><div class="size-full bg-linear-to-r from-white to-white" /></div>
             <img src="white.png" class={`${at} left-[160px]`} style={{ y: t }} />
             <svg viewBox="0 0 30 20" class={`${at} left-[200px]`} style={{ y: t }}><rect width="30" height="20" fill="white" /></svg>
           </div>"#,
    );
    let out = dir.0.join("out.bgra");
    // SVGs as rasters, and as GPU paths.
    for svg_gpu in ["0", "1"] {
        let output = Command::new(env!("CARGO_BIN_EXE_gve"))
            .env("GVE_SVG_GPU", svg_gpu)
            .args(["render", &scene, "--format", "raw", "-o", out.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let frames = fs::read(&out).unwrap();
        for (i, name) in ["box", "rounded", "border", "gradient", "image", "svg"].iter().enumerate() {
            for frame in 0..=10_usize {
                let row = |y| f64::from(frames[((frame * 60 + y) * 320 + i * 40 + 15) * 4]);
                let moved = frame as f64 / 10.;
                let expected = [255. * (1. - moved), 255. * moved];
                let edges = [row(20), row(40)];
                let near = edges.iter().zip(expected).all(|(a, b)| (a - b).abs() < 6.);
                assert!(
                    near,
                    "{name} (GVE_SVG_GPU={svg_gpu}) {moved}px down: its top and bottom edges are \
                     {edges:?}, not {expected:?}"
                );
            }
        }
    }
}

#[test]
fn still_frames_come_out_like_frames_drawn_alone() {
    let dir = TempDir::new("still");
    // Still, moving (blurred), still where it stopped, a cut, still to the end.
    let scene = dir.scene(
        r#"import { interpolate } from "gve"
           export const meta = { width: 64, height: 32, fps: 10, duration: 1.2 }
           export default ({ t }: { t: number }) => <div class="size-full bg-black">
             <div class="absolute size-[16px] bg-white" style={{
               x: interpolate(t, [0.3, 0.6], [0, 40], { extrapolateLeft: "clamp", extrapolateRight: "clamp" }),
               y: t < 0.85 ? 0 : 8,
             }} />
           </div>"#,
    );
    let out = dir.0.join("out.bgra");
    let render = |range: &str| {
        let out = out.to_str().unwrap();
        let args = ["render", &scene, "--range", range, "--motion-blur", "4"];
        let output = gve(&[&args[..], &["--format", "raw", "-o", out]].concat());
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        fs::read(out).unwrap()
    };
    let video = render("0..12");
    let frames: Vec<_> = video.chunks(64 * 32 * 4).collect();
    assert_eq!(frames.len(), 12);
    for (i, frame) in frames.iter().enumerate() {
        assert!(*frame == render(&format!("{i}..{}", i + 1)), "frame {i}");
    }
}

#[test]
fn what_moves_together_moves_as_one_picture() {
    let dir = TempDir::new("one-picture");
    // Half a pixel down and right: every edge covers half of the pixels it crosses.
    let scene = dir.scene(
        r#"export const meta = { width: 400, height: 120, fps: 10, duration: 0.1 }
           const half = { x: 0.5, y: 0.5 }
           export default () => <div class="size-full bg-black">
             <div class="absolute left-[20px] top-[20px] flex" style={half}>
               <div class="w-[30px] h-[60px] bg-[#00ff00]" /><div class="w-[30px] h-[60px] bg-[#00ff00]" />
             </div>
             <div class="absolute left-[120px] top-[20px] w-[80px] h-[60px] border-8 border-[#0000ff] bg-white" style={half} />
             <div class="absolute left-[230px] top-[20px] size-[60px] overflow-hidden" style={half}>
               <div class="absolute -left-[20px] -top-[20px] size-[200px] bg-white" />
             </div>
             <div class="absolute left-[320px] top-[20px] size-[60px] bg-white" style={{ ...half, opacity: 0.5 }}>
               <div class="m-4 size-[20px] bg-[#ff0000]" />
             </div>
           </div>"#,
    );
    let out = dir.0.join("out.bgra");
    let output = gve(&["render", &scene, "--format", "raw", "-o", out.to_str().unwrap()]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let frame = fs::read(&out).unwrap();
    for (what, x, y, [r, g, b]) in [
        ("where two boxes touch", 50, 50, [0, 255, 0]),
        ("a border's outer edge, without the white inside it", 160, 20, [0, 0, 128]),
        ("the edge overflow-hidden cuts", 260, 20, [128, 128, 128]),
        ("a faded box's edge", 370, 20, [64, 64, 64]),
        ("in a faded box", 370, 40, [128, 128, 128]),
        ("a box in a faded box", 346, 46, [128, 0, 0]),
    ] {
        let pixel = &frame[(y * 400 + x) * 4..][..3];
        let near = pixel.iter().zip([b, g, r]).all(|(a, b): (&u8, u8)| a.abs_diff(b) <= 2);
        assert!(near, "{what}: {pixel:?} (BGR), not {:?}", [b, g, r]);
    }
}

#[test]
fn letters_move_by_fractions_and_percentages_center_on_whole_pixels() {
    let dir = TempDir::new("fractions");
    // Down by a fifth and four fifths of a pixel.
    let scene = dir.scene(
        r#"export const meta = { width: 320, height: 100, fps: 10, duration: 0.2 }
           export default ({ frame }: { frame: number }) => {
             const y = frame === 0 ? 0.2 : 0.8
             return <div class="size-full bg-black text-white">
               <p class="absolute left-[20px] top-[20px] text-[40px] leading-[50px] font-bold" style={{ y }}>H</p>
               <div class="absolute left-[150px] top-[50px] size-[41px] bg-white" style={{ x: "-50%", y: "-50%" }} />
               <div class="absolute left-[210px] top-[50px] size-[41px] bg-white" style={{ x: "-50%", y: "-50%", perspective: 800 }} />
               <div class="absolute left-[280px] top-[40px] size-[20px]" style={{ scale: 2 }}>
                 <div class="size-[10px] bg-white" style={{ y: `${y * 5}%` }} />
               </div>
             </div>
           }"#,
    );
    let out = dir.0.join("out.bgra");
    let output = gve(&["render", &scene, "--format", "raw", "-o", out.to_str().unwrap()]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let frames = fs::read(&out).unwrap();
    // The top and bottom pixels of what's white at `x`.
    let edges = |frame: usize, x: usize| {
        let column = (0..100).map(|y| frames[((frame * 100 + y) * 320 + x) * 4]);
        let white: Vec<_> = column.filter(|v| *v > 0).collect();
        [white[0], white[white.len() - 1]]
    };
    let (stem, centered, in_3d, in_scaled) = (27, 150, 210, 275);
    for x in [stem, in_scaled] {
        let ([top, bottom], [later_top, later_bottom]) = (edges(0, x), edges(1, x));
        assert!(top > later_top && bottom < later_bottom, "at x {x}: {:?} {:?}", edges(0, x), edges(1, x));
    }
    assert_eq!([edges(0, centered), edges(1, centered)], [[255; 2]; 2]);
    assert_eq!([edges(0, in_3d), edges(1, in_3d)], [[255; 2]; 2]);
}

#[test]
fn a_static_svg_with_a_fractional_size_is_not_drawn_again_as_it_moves() {
    let dir = TempDir::new("svg-moves");
    // 40.5px high in its box, so moving it changes how many pixels high it lands.
    let scene = dir.scene(
        r#"import { useFrame } from "gve"
           export const meta = { width: 200, height: 200, fps: 30, duration: 1 }
           export default () => <div class="size-full">
             <svg class="absolute w-[81px] h-[60px]" viewBox="0 0 40 20" style={{ y: useFrame() * 1.3 }}>
               <rect width="40" height="20" fill="red" />
             </svg>
           </div>"#,
    );
    let out = dir.0.join("out.mp4");
    let output = Command::new(env!("CARGO_BIN_EXE_gve"))
        .env("GVE_SVG_GPU", "0")
        .args(["render", &scene, "-o", out.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(json["svg"]["rasters"].as_u64().unwrap() <= 2, "{}", json["svg"]);
}

#[test]
fn render_summary_names_the_gpu_and_its_backend() {
    let dir = TempDir::new("gpu");
    let scene = dir.scene(
        r#"export const meta = { width: 64, height: 64, fps: 30, duration: 0.1 }
           export default () => <div class="size-full bg-sky-500" />"#,
    );
    let out = dir.0.join("out.mp4");
    let out = out.to_str().unwrap();
    let output = gve(&["render", &scene, "-o", out, "--json"]);
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    let gpu = json["gpu"].as_str().unwrap();
    // "<adapter> (<backend>)", e.g. "llvmpipe (LLVM 15.0.7, 256 bits) (Vulkan)".
    assert!(gpu.len() > 3 && gpu.ends_with(')'), "{gpu}");

    let output = gve(&["render", &scene, "-o", out]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(&format!("gpu={gpu} |")), "{stderr}");
}

#[test]
fn frame_and_render_say_what_they_wrote() {
    let dir = TempDir::new("wrote");
    let scene = dir.scene(
        r#"export const meta = { width: 64, height: 32, fps: 10, duration: 1 }
           export default () => <div class="size-full bg-sky-500" />"#,
    );
    let [png, mp4] = ["f.png", "v.mp4"].map(|f| dir.0.join(f).to_str().unwrap().to_owned());

    let output = gve(&["frame", &scene, "--t", "0", "--scale", "0.5", "-o", &png]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout, format!("wrote {png} (32×16)\n"));

    // On stderr, since `--format raw -o -` writes the video to stdout.
    let output = gve(&["render", &scene, "--range", "2..8", "-o", &mp4]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let wrote = format!("wrote {mp4} (64×32): 6 frames, 0.60s\n");
    assert!(stderr.contains(&wrote), "{stderr}");
    assert!(output.stdout.is_empty());
}

/// `<audio>` nodes in a 6 s scene, next to a stereo 1 kHz tone (`tone.wav`) at -20 dBFS until 3 s,
/// silent after. A steady one measures -20 LUFS; the blocks where it stops take off 0.2.
fn tone_scene(dir: &TempDir, audio: &str) -> String {
    let tone = "aevalsrc=0.1*sin(2*PI*1000*t)*lt(t\\,3):s=48000:d=6,pan=stereo|c0=c0|c1=c0";
    make_audio(dir, tone, "tone.wav");
    dir.scene(&format!(
        r#"export const meta = {{ width: 64, height: 64, fps: 10, duration: 6 }}
           export default () => <div>{audio}</div>"#
    ))
}

fn make_audio(dir: &TempDir, source: &str, name: &str) -> String {
    let path = dir.0.join(name).to_str().unwrap().to_owned();
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", source])
        .args(["-c:a", "pcm_f32le", &path])
        .status()
        .unwrap();
    assert!(made.success());
    path
}

fn probe(path: &str) -> Value {
    let output = gve(&["probe", path, "--json"]);
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&output.stderr)))
}

#[track_caller]
fn assert_near(value: &Value, expected: f64, tolerance: f64) {
    let near = value
        .as_f64()
        .is_some_and(|v| (v - expected).abs() <= tolerance);
    assert!(near, "{value}, expected {expected} ± {tolerance}");
}

#[test]
fn probe_measures_a_scenes_mix_like_the_video_rendered_from_it() {
    let dir = TempDir::new("probe-scene");
    let scene = tone_scene(&dir, r#"<audio src="tone.wav" />"#);
    let mp4 = dir.0.join("out.mp4").to_str().unwrap().to_owned();
    let render = gve(&["render", &scene, "-o", &mp4]);
    assert!(
        render.status.success(),
        "{}",
        String::from_utf8_lossy(&render.stderr)
    );
    // AAC overshoots where the tone stops.
    for (path, peak_tolerance) in [(&scene, 0.1), (&mp4, 1.5)] {
        let audio = &probe(path)["audio"];
        assert_near(&audio["loudness_lufs"], -20.2, 0.3);
        assert_near(&audio["true_peak_dbtp"], -20.0, peak_tolerance);
        assert_eq!(audio["silent"].as_array().unwrap().len(), 1, "{audio}");
        assert_near(&audio["silent"][0]["start"], 3.0, 0.05);
        assert_near(&audio["silent"][0]["end"], 6.0, 0.05);
    }
    assert_eq!(probe(&scene)["audio"]["over_full_scale_db"], 0.0);

    let text = String::from_utf8(gve(&["probe", &scene]).stdout).unwrap();
    for part in [
        "loudness -20.",
        "true peak -20.0 dBTP",
        "silent from 3.00s to 6.00s",
    ] {
        assert!(text.contains(part), "no '{part}' in {text}");
    }
}

#[test]
fn probe_says_how_far_a_scenes_mix_goes_over_full_scale() {
    let dir = TempDir::new("probe-over");
    // 16 tones of 0.1 peak at 1.6.
    let scene = tone_scene(
        &dir,
        r#"{Array.from({ length: 16 }, (_, i) => <audio key={i} src="tone.wav" />)}"#,
    );
    assert_near(&probe(&scene)["audio"]["over_full_scale_db"], 4.1, 0.05);
    let text = String::from_utf8(gve(&["probe", &scene]).stdout).unwrap();
    assert!(text.contains("4.1 dB over full scale"), "{text}");
}

#[test]
fn probe_counts_a_video_without_sound_yet_or_any_more_as_silent() {
    let dir = TempDir::new("probe-partial");
    let tone = make_audio(&dir, "sine=f=1000:r=48000:d=3", "tone.wav");
    let video = dir.0.join("partial.mp4").to_str().unwrap().to_owned();
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", "color=s=64x64:r=10:d=10"])
        .args(["-itsoffset", "3", "-i", &tone, "-map", "0:v", "-map", "1:a", &video])
        .status()
        .unwrap();
    assert!(made.success());
    let silent = &probe(&video)["audio"]["silent"];
    assert_eq!(silent.as_array().unwrap().len(), 2, "{silent}");
    assert_near(&silent[0]["start"], 0.0, 0.05);
    assert_near(&silent[0]["end"], 3.0, 0.05);
    assert_near(&silent[1]["start"], 6.0, 0.05);
    assert_near(&silent[1]["end"], 10.0, 0.05);
}

#[test]
fn probe_has_no_numbers_where_there_is_nothing_to_measure() {
    let dir = TempDir::new("probe-none");
    let scene = tone_scene(&dir, "");
    assert_eq!(probe(&scene)["audio"], Value::Null);
    let text = String::from_utf8(gve(&["probe", &scene]).stdout).unwrap();
    assert!(text.contains("no audio"), "{text}");

    let silent = make_audio(&dir, "anullsrc=r=48000:d=3", "silent.wav");
    let audio = &probe(&silent)["audio"];
    assert_eq!(audio["loudness_lufs"], Value::Null);
    assert_eq!(audio["true_peak_dbtp"], Value::Null);
    assert_eq!(audio["silent"], json!([{ "start": 0.0, "end": 3.0 }]));

    let short = make_audio(&dir, "sine=f=1000:r=48000:d=0.1", "short.wav");
    let audio = &probe(&short)["audio"];
    assert_eq!(audio["loudness_lufs"], Value::Null);
    assert_near(&audio["true_peak_dbtp"], -18.1, 0.2);
    let text = String::from_utf8(gve(&["probe", &short]).stdout).unwrap();
    assert!(text.contains("loudness none"), "{text}");
}
