use std::path::PathBuf;

use serde_json::json;

use super::Scene;
use crate::tree::Node;

/// Writes `files` into a fresh project folder and returns the path of `scene.tsx` in it.
fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("gve-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (path, contents) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }
    root.join("scene.tsx")
}

const META: &str = "export const meta = { width: 640, height: 360, fps: 30, duration: 2 };";

#[test]
fn renders_a_scene_with_relative_tsx_json_and_text_imports() {
    let scene = project(
        "imports",
        &[
            (
                "scene.tsx",
                &format!(
                    r#"import {{ Sequence }} from "gve";
                    import Title from "./components/Title";
                    import data from "./data.json";
                    import subs from "./subs.srt";
                    import notes from "./NOTES.TXT";
                    import Shout from "./Shout.TSX";
                    {META}
                    export default function Video() {{
                      return <main class="size-full">
                        <Sequence from={{1}} name="Intro"><Title text={{data.title}} /></Sequence>
                        {{data.tags.map((tag) => <span {{...tag}} key={{tag.id}} />)}}
                        <pre>{{subs}}</pre>
                        <Shout>{{notes}}</Shout>
                      </main>;
                    }}"#
                ),
            ),
            (
                "components/Title.tsx",
                r#"import { useTime } from "gve";
                export default function Title({ text }: { text: string }) {
                  return <h1 class="text-8xl">{text} at {useTime()}</h1>;
                }"#,
            ),
            (
                "data.json",
                r#"{ "title": "Hello", "tags": [{ "id": "a", "class": "tag" }] }"#,
            ),
            ("NOTES.TXT", "upper-case extensions work"),
            (
                "Shout.TSX",
                "export default ({ children }: { children: string }) => <b>{children}</b>;",
            ),
            (
                "subs.srt",
                "1\r\n00:00:01,000 --> 00:00:02,000\r\n\"Hi\" ${x} \\ `\r\n",
            ),
        ],
    );
    let scene = Scene::load(&scene).unwrap();
    let expected: Node = serde_json::from_value(json!({
        "type": "div", "props": { "class": "size-full" }, "children": [{
            "type": "sequence", "props": { "name": "Intro", "from": 1, "duration": 1 }, "children": [
                { "type": "div", "props": { "class": "text-8xl" }, "children": ["Hello at 0.5"] }
            ]
        }, { "type": "span", "props": { "id": "a", "class": "tag" }, "children": [] },
        { "type": "div", "props": {}, "children": ["1\r\n00:00:01,000 --> 00:00:02,000\r\n\"Hi\" ${x} \\ `\r\n"] },
        { "type": "span", "props": { "class": "font-bold" }, "children": ["upper-case extensions work"] }]
    }))
    .unwrap();
    assert_eq!(scene.frame(1.5).unwrap(), expected);
}

#[test]
fn runtime_errors_point_to_the_original_line_and_column() {
    let boom_line = r#"  const icon = "🎉"; return icon + missing(value);"#;
    let scene = project(
        "runtime-error",
        &[
            (
                "scene.tsx",
                // The failed (and caught) import must not mask the later runtime error.
                &format!(
                    "import Boom from \"./Boom\";\n{META}\nawait import(\"./nope\").catch(() => null);\nexport default () => <Boom />;\n"
                ),
            ),
            (
                "Boom.tsx",
                &format!(
                    "type Props = {{\n  label?: string;\n}};\n\nexport default function Boom(_: Props) {{\n  const value: number = 1;\n{boom_line}\n}}\n"
                ),
            ),
        ],
    );
    let error = format!("{:#}", Scene::load(&scene).unwrap().frame(0.0).unwrap_err());
    let location = format!("{}:7:", scene.with_file_name("Boom.tsx").display());
    assert!(
        error.contains("ReferenceError: missing is not defined"),
        "{error}"
    );
    assert!(
        error.contains(&location),
        "expected {location} in:\n{error}"
    );
    // The caret sits under `missing`, even after a two-unit emoji.
    let caret = " ".repeat(
        boom_line[..boom_line.find("missing").unwrap()]
            .chars()
            .count(),
    );
    assert!(
        error.contains(&format!("7 | {boom_line}\n  | {caret}^")),
        "{error}"
    );
}

#[test]
fn runaway_or_escaping_scenes_fail_with_clear_errors() {
    let outside = std::env::temp_dir().join(format!("gve-test-outside-{}.tsx", std::process::id()));
    std::fs::write(&outside, "export default 1;").unwrap();
    let cases = [
        (
            "loop",
            "export default () => { while (true) {} };",
            "frame(t=0) exceeded 2s: infinite loop?",
        ),
        (
            "memory",
            "export default () => { const a = []; while (true) a.push(new Array(1e6).fill(0)); };",
            "frame(t=0) exceeded the 512 MB memory limit",
        ),
        (
            "parent",
            "import x from \"../x\";\nexport default () => <p>{x}</p>;",
            "outside the project folder",
        ),
        (
            "symlink",
            "import x from \"./link\";\nexport default () => <p>{x}</p>;",
            "outside the project folder",
        ),
        (
            "unsupported",
            "import x from \"./logo.PNG\";\nexport default () => <p>{x}</p>;",
            "can't import a .png file; import code (.tsx, .ts, .jsx, .js), .json or text",
        ),
    ];
    for (name, body, expected) in cases {
        let scene = project(
            name,
            &[
                ("scene.tsx", &format!("{META}\n{body}\n")),
                ("logo.PNG", ""),
            ],
        );
        std::os::unix::fs::symlink(&outside, scene.with_file_name("link.tsx")).unwrap();
        let error = match Scene::load(&scene) {
            Ok(scene) => format!("{:#}", scene.frame(0.0).unwrap_err()),
            Err(error) => format!("{error:#}"),
        };
        assert!(
            error.contains(expected),
            "{name}: expected {expected:?} in:\n{error}"
        );
    }
}

#[test]
fn syntax_errors_report_file_line_and_code() {
    let scene = project(
        "syntax-error",
        &[("scene.tsx", &format!("{META}\nconst x: number = ;\n"))],
    );
    let error = format!("{:#}", Scene::load(&scene).err().expect("load should fail"));
    let location = format!("{}:2:", scene.display());
    assert!(
        error.contains(&location),
        "expected {location} in:\n{error}"
    );
    assert!(error.contains("2 | const x: number = ;"), "{error}");
}

#[test]
fn randomness_and_time_are_deterministic() {
    let scene = project(
        "random",
        &[(
            "scene.tsx",
            &format!(
                "{META}\nexport default () => <div>{{Math.random()}} {{[Date.now(), new Date(2024, 0, 1, 12).toISOString(), new Date(\"2024-01-01T12:00\").getHours(), typeof WeakRef].join(\" \")}}</div>;\n"
            ),
        )],
    );
    let (a, b) = (Scene::load(&scene).unwrap(), Scene::load(&scene).unwrap());
    let at_half = a.frame(0.5).unwrap();
    b.frame(1.0).unwrap();
    assert_eq!(
        b.frame(0.5).unwrap(),
        at_half,
        "same frame, same values, whatever ran before"
    );
    assert_ne!(
        a.frame(0.6).unwrap(),
        at_half,
        "different frames, different values"
    );
    let Node::Element(div) = at_half else {
        panic!("expected an element")
    };
    let [Node::Text(text)] = div.children.as_slice() else {
        panic!("expected text")
    };
    // Frozen clock, UTC on every machine, no GC-dependent globals.
    let rest = text.split_once(' ').unwrap().1;
    assert_eq!(rest, "0 2024-01-01T12:00:00.000Z 12 undefined");
}

#[test]
fn declarations_are_valid_typescript_for_gve_and_its_jsx_runtime() {
    let dts = super::declarations();
    let allocator = oxc::allocator::Allocator::default();
    let source_type = oxc::span::SourceType::d_ts();
    let parsed = oxc::parser::Parser::new(&allocator, &dts, source_type).parse();
    let errors: Vec<_> = parsed
        .diagnostics
        .errors()
        .map(|e| e.message.to_string())
        .collect();
    assert!(errors.is_empty(), "{errors:?}\n{dts}");
    for needle in [
        "declare module \"gve\" {",
        "declare module \"gve/jsx-runtime\" {",
        "export namespace JSX",
        "export function interpolate(",
        "declare module \"*.srt\" {\n  const text: string;\n  export default text;\n}",
        "declare module \"*.md\" {",
        "declare module \"gve/kit\" {",
        "export function Counter(",
    ] {
        assert!(dts.contains(needle), "missing {needle} in:\n{dts}");
    }
    // Internal files are merged into the public module that reaches them, never declared alone.
    for internal in [
        "\"gve/time\"",
        "\"gve/titles\"",
        "\"gve/shared\"",
        ".ts\";",
        ".tsx\";",
    ] {
        assert!(!dts.contains(internal), "{internal} leaked into:\n{dts}");
    }
}
