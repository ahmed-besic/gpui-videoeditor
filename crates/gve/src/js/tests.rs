use std::path::PathBuf;

use rquickjs::{Context, Runtime, Value};

use super::{NodeAtoms, Scene, decode_node};
use crate::tree::{Element, Kind as ElementKind, Node};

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
    let mut tag_span = Element::new(ElementKind::Span {}, "tag", Vec::new());
    tag_span.id = Some("a".into());
    let expected = Node::Element(Element::new(
        ElementKind::Div {},
        "size-full",
        vec![
            Node::Element(Element::new(
                ElementKind::Sequence {
                    name: "Intro".into(),
                    from: 1.0,
                    duration: 1.0,
                    exiting: false,
                },
                "",
                vec![Node::Element(Element::new(
                    ElementKind::Div {},
                    "text-8xl",
                    vec![Node::Text("Hello at 0.5".into())],
                ))],
            )),
            Node::Element(tag_span),
            Node::Element(Element::new(
                ElementKind::Div {},
                "",
                vec![Node::Text(
                    "1\r\n00:00:01,000 --> 00:00:02,000\r\n\"Hi\" ${x} \\ `\r\n".into(),
                )],
            )),
            Node::Element(Element::new(
                ElementKind::Span {},
                "font-bold",
                vec![Node::Text("upper-case extensions work".into())],
            )),
        ],
    ));
    assert_eq!(scene.frame(1.5).unwrap(), expected);
}

#[test]
fn decode_node_validates_strictly_drops_fn_symbol_props_and_formats_style_values() {
    let runtime = Runtime::new().unwrap();
    let context = Context::full(&runtime).unwrap();
    context.with(|ctx| {
        let atoms = NodeAtoms::new(&ctx).unwrap();
        let decode = |expr: &str| {
            let val: Value = ctx.eval(expr).unwrap();
            let mut dropped = Vec::new();
            let res = decode_node(&ctx, val, &atoms, &mut |tag, prop, _| {
                dropped.push(format!("<{tag} {prop}>"));
            });
            (res, dropped)
        };

        // Valid element with common + specific props + integral float in style.
        let (node, dropped) = decode(
            r#"({
                type: "div",
                props: { class: "flex", style: { opacity: 0.5, zIndex: 2.5 * 2 }, onClick: () => 1, ref: () => {}, data: Symbol() },
                children: ["hi", { type: "img", props: { src: "a.png", id: "logo" }, children: [] }]
            })"#,
        );
        let Node::Element(div) = node.unwrap() else {
            panic!("expected an element");
        };
        assert_eq!((div.kind, div.class.as_str()), (ElementKind::Div {}, "flex"));
        assert_eq!(div.style["opacity"], serde_json::json!(0.5));
        assert_eq!(div.style["zIndex"].to_string(), "5");
        assert_eq!(dropped, ["<div onClick>", "<div ref>", "<div data>"]);
        assert_eq!(div.children[0], Node::Text("hi".into()));
        let Node::Element(img) = &div.children[1] else {
            panic!("expected an element");
        };
        assert_eq!(
            (&img.kind, img.id.as_deref()),
            (
                &ElementKind::Img {
                    src: "a.png".into()
                },
                Some("logo")
            )
        );

        // Strictness: unknown types, unknown non-fn props, missing required fields, BigInt in style.
        for (expr, expected) in [
            (
                r#"({ type: "p", props: {}, children: [] })"#,
                "unknown variant `p`",
            ),
            (
                r#"({ type: "div", props: { onClick: 1 }, children: [] })"#,
                "unknown field `onClick`",
            ),
            (
                r#"({ type: "img", props: { src: "a.png", alt: "" }, children: [] })"#,
                "unknown field `alt`",
            ),
            (
                r#"({ type: "video", props: { src: "a.mp4", time: 0, rate: 1, volume: 1, muted: false }, children: [] })"#,
                "missing field `key`",
            ),
            (
                r#"({ type: "div", props: { style: { opacity: 1n } }, children: [] })"#,
                "BigInt",
            ),
        ] {
            let err = decode(expr).0.unwrap_err().to_string();
            assert!(err.contains(expected), "{expr}: {err}");
        }
    });

    // Dropped-prop warnings fire once per prop name per scene across frames.
    let path = project(
        "dropped-props",
        &[(
            "scene.tsx",
            &format!(
                "{META}\nexport default () => (\n  <div onClick={{() => 1}} ref={{() => {{}}}} data={{Symbol()}}>\n    <div onClick={{() => 2}}>hi</div>\n  </div>\n);\n"
            ),
        )],
    );
    let scene = Scene::load(&path).unwrap();
    scene.collect_warnings();
    scene.frame(0.0).unwrap();
    scene.frame(0.5).unwrap();
    let warnings = scene.take_warnings();
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert!(
        warnings.iter().any(|w| w.at == "<div onClick>"
            && w.message
                == "<div onClick>: event handlers and refs do nothing in a video; dropped"),
        "{warnings:?}"
    );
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
fn a_scene_with_its_own_jsx_runtime_loads_for_reports_too() {
    let scene = project(
        "own-jsx",
        &[
            ("myjsx/jsx-runtime.ts", r#"export { jsx, jsxs } from "gve/jsx-runtime""#),
            (
                "scene.tsx",
                r#"/** @jsxImportSource ./myjsx */
                   export const meta = { width: 64, height: 64, fps: 30, duration: 1 }
                   export default () => <div>hello</div>"#,
            ),
        ],
    );
    let tree = |scene: Scene| scene.frame(0.).unwrap();
    assert_eq!(
        tree(Scene::load_with_sources(&scene).unwrap()),
        tree(Scene::load(&scene).unwrap())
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
            // 64 MB buffers reach the limit in a few steps, well inside the time budget under load.
            "export default () => { const a = []; while (true) a.push(new ArrayBuffer(64 << 20)); };",
            "frame(t=0) exceeded the 512 MB memory limit",
        ),
        (
            "parent",
            "import x from \"../x\";\nexport default () => <p>{x}</p>;",
            "outside the project folder",
        ),
        #[cfg(unix)]
        (
            "symlink",
            "import x from \"./link\";\nexport default () => <p>{x}</p>;",
            "outside the project folder",
        ),
        (
            "unsupported",
            "import x from \"./logo.PNG\";\nexport default () => <p>{x}</p>;",
            "can't import a .png file; import code (.tsx, .ts, .jsx, .js, .mjs, .cjs), .json or text",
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
        #[cfg(unix)]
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
#[cfg(unix)] // pnpm-style symlinked packages
fn imports_npm_packages_from_node_modules() {
    let scene = project(
        "packages",
        &[
            (
                "node_modules/esm-pkg/package.json",
                r#"{ "type": "module", "exports": {
                  ".": { "types": "./index.d.ts", "node": "./node.js", "require": "./main.cjs", "import": "./main.mjs", "default": "./wrong.js" },
                  "./feature": { "import": "./feature.js" },
                  "./icons/*": "./icons/*.js"
                } }"#,
            ),
            (
                "node_modules/esm-pkg/main.mjs",
                "export const kind = \"esm\";",
            ),
            (
                "node_modules/esm-pkg/feature.js",
                "export default \"feature\";",
            ),
            (
                "node_modules/esm-pkg/icons/star.js",
                "export default \"star\";",
            ),
            // CommonJS: extensionless `main`, a cycle, JSON, a nested package, globals.
            (
                "node_modules/cjs-pkg/package.json",
                r#"{ "name": "cjs-pkg", "main": "lib/index" }"#,
            ),
            (
                "node_modules/cjs-pkg/lib/index.js",
                r#"exports.early = true;
                const a = require("./a");
                module.exports = { sawEarly: a.sawEarly, sum: require("helper").add(1, 2), now: Date.now(), name: require("../package.json").name };"#,
            ),
            (
                "node_modules/cjs-pkg/lib/a.js",
                r#"exports.sawEarly = require("./index").early;"#,
            ),
            (
                "node_modules/cjs-pkg/node_modules/helper/index.js",
                "module.exports = { add: (x, y) => x + y };",
            ),
            (
                "node_modules/@scope/pkg/package.json",
                r#"{ "module": "esm.js", "main": "missing.cjs" }"#,
            ),
            (
                "node_modules/@scope/pkg/esm.js",
                "export default \"scoped\";",
            ),
            (
                "node_modules/@scope/pkg/extra/index.js",
                "export const extra = \"deep\";",
            ),
            // pnpm: `pnpm-b` is only reachable from `pnpm-a`'s real location.
            (
                "node_modules/.pnpm/pnpm-a@1.0.0/node_modules/pnpm-a/index.js",
                "import b from \"pnpm-b\";\nexport default `a+${b}`;",
            ),
            (
                "node_modules/.pnpm/pnpm-b@1.0.0/node_modules/pnpm-b/index.js",
                "export default \"b\";",
            ),
            (
                "node_modules/uses-fs/index.js",
                "import { readFileSync } from \"fs\";\nexport default readFileSync;",
            ),
            (
                "node_modules/uses-window/index.js",
                "export default window.innerWidth;",
            ),
            // CommonJS runs where it's imported, after `setup` ran.
            ("setup.ts", "Reflect.set(globalThis, \"CONFIG\", 42);"),
            (
                "node_modules/reads-config/index.js",
                "module.exports = globalThis.CONFIG;",
            ),
            // Named exports found statically, through a re-export.
            (
                "node_modules/reexport/index.js",
                "module.exports = require(\"./impl\");",
            ),
            (
                "node_modules/reexport/impl.js",
                r#"Object.defineProperty(exports, "defined", { enumerable: true, value: "d" });
                module.exports.plain = "p";"#,
            ),
            // Node-isms: `#!`, `process.env.NODE_ENV`, `global`, folder `main`, `require.resolve`.
            (
                "node_modules/cjs-extras/index.js",
                r#"#!/usr/bin/env node
                exports.env = process.env.NODE_ENV;
                exports.global = global === globalThis;
                exports.lib = require("./lib");
                exports.resolved = require.resolve("./lib").endsWith("node_modules/cjs-extras/lib/entry.js");
                exports.same = module.require("./lib") === require("./lib");"#,
            ),
            (
                "node_modules/cjs-extras/lib/package.json",
                r#"{ "main": "entry.js" }"#,
            ),
            (
                "node_modules/cjs-extras/lib/entry.js",
                "module.exports = \"entry\";",
            ),
            // package.json `imports`, with the `node` condition skipped.
            (
                "node_modules/hash-imports/package.json",
                r##"{ "imports": { "#dep": { "node": "./node.js", "default": "./browser.js" } } }"##,
            ),
            (
                "node_modules/hash-imports/index.js",
                "import dep from \"#dep\";\nexport default dep;",
            ),
            (
                "node_modules/hash-imports/browser.js",
                "export default \"browser\";",
            ),
            // A dual package (no `exports`): imported and required, it's one instance.
            (
                "node_modules/dual/package.json",
                r#"{ "module": "esm.js", "main": "cjs.js" }"#,
            ),
            ("node_modules/dual/esm.js", "export const id = {};"),
            ("node_modules/dual/cjs.js", "exports.id = {};"),
            (
                "node_modules/requires-dual/index.js",
                "module.exports = require(\"dual\");",
            ),
            // Exports a static scan can't see, from a path longer than the 63 bytes QuickJS
            // keeps of a module's name in its error.
            (
                "node_modules/hidden/package.json",
                r#"{ "main": "./lib/exports-that-a-static-scan-of-commonjs-cannot-see.js" }"#,
            ),
            (
                "node_modules/hidden/lib/exports-that-a-static-scan-of-commonjs-cannot-see.js",
                "Object.assign(module.exports, { secret: 1 });",
            ),
            // `"type": "module"`: ES module semantics without `import`/`export`.
            ("node_modules/typed/package.json", r#"{ "type": "module" }"#),
            (
                "node_modules/typed/index.js",
                "globalThis.TOP_THIS = typeof this;",
            ),
        ],
    );
    let root = scene.parent().unwrap();
    let outside = std::env::temp_dir().join(format!("gve-test-outside-pkg-{}", std::process::id()));
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("index.js"), "export default \"escaped\";").unwrap();
    let modules = root.join("node_modules");
    for (target, link) in [
        (
            PathBuf::from(".pnpm/pnpm-a@1.0.0/node_modules/pnpm-a"),
            modules.join("pnpm-a"),
        ),
        (
            PathBuf::from("../../pnpm-b@1.0.0/node_modules/pnpm-b"),
            modules.join(".pnpm/pnpm-a@1.0.0/node_modules/pnpm-b"),
        ),
        (outside.clone(), modules.join("escapee")),
    ] {
        std::os::unix::fs::symlink(target, link).unwrap();
    }
    let cases: [(&str, &str, &str, Result<&str, &str>); 16] = [
        (
            "esm",
            r#"import { kind } from "esm-pkg"; import feature from "esm-pkg/feature"; import star from "esm-pkg/icons/star";"#,
            "[kind, feature, star]",
            Ok("esm,feature,star"),
        ),
        (
            "cjs",
            r#"import cjs, { sawEarly, sum } from "cjs-pkg";"#,
            "[sawEarly, sum, cjs.now, cjs.name]",
            Ok("true,3,0,cjs-pkg"),
        ),
        (
            "scoped",
            r#"import scoped from "@scope/pkg"; import { extra } from "@scope/pkg/extra";"#,
            "[scoped, extra]",
            Ok("scoped,deep"),
        ),
        ("pnpm", r#"import a from "pnpm-a";"#, "a", Ok("a+b")),
        (
            "builtin",
            r#"import f from "uses-fs";"#,
            "f",
            Err(
                "GVE scenes run without Node or a browser: uses-fs needs \"fs\"; use a DOM-free package",
            ),
        ),
        (
            "dom",
            r#"import w from "uses-window";"#,
            "w",
            Err(
                "GVE scenes run without Node or a browser: uses-window needs `window`; use a DOM-free package",
            ),
        ),
        (
            "escape",
            r#"import x from "escapee";"#,
            "x",
            Err("can't import \"escapee\": it's outside the project folder"),
        ),
        (
            "order",
            r#"import "./setup"; import config from "reads-config";"#,
            "config",
            Ok("42"),
        ),
        (
            "reexport",
            r#"import { defined, plain } from "reexport";"#,
            "[defined, plain]",
            Ok("d,p"),
        ),
        (
            "node-isms",
            r#"import { env, global as g, lib, resolved, same } from "cjs-extras";"#,
            "[env, g, lib, resolved, same]",
            Ok("production,true,entry,true,true"),
        ),
        (
            "hash-imports",
            r#"import dep from "hash-imports";"#,
            "dep",
            Ok("browser"),
        ),
        (
            "dual",
            r#"import { id } from "dual"; import required from "requires-dual";"#,
            "id === required.id",
            Ok("true"),
        ),
        (
            "type-module",
            r#"import "typed";"#,
            "Reflect.get(globalThis, \"TOP_THIS\")",
            Ok("undefined"),
        ),
        (
            "hidden",
            r#"import { secret } from "hidden";"#,
            "secret",
            Err("is CommonJS and doesn't visibly export `secret`: import its default export"),
        ),
        (
            // The CommonJS runtime reads files: scene code must not reach it.
            "no-require-global",
            "",
            "Object.getOwnPropertyNames(globalThis).filter((name) => name.includes(\"require\"))",
            Ok(""),
        ),
        (
            "missing",
            r#"import x from "left-pad";"#,
            "x",
            Err(
                "can't find the package \"left-pad\": run `npm install left-pad` in the project folder",
            ),
        ),
    ];
    for (name, imports, value, expected) in cases {
        let path = root.join(format!("{name}.tsx"));
        std::fs::write(
            &path,
            format!("{imports}\n{META}\nexport default () => <p>{{String({value})}}</p>;\n"),
        )
        .unwrap();
        let text = Scene::load(&path)
            .and_then(|scene| scene.frame(0.0))
            .map(|node| {
                let Node::Element(p) = node else {
                    panic!("{name}: expected an element")
                };
                let [Node::Text(text)] = p.children.as_slice() else {
                    panic!("{name}: expected text")
                };
                text.clone()
            });
        match (text, expected) {
            (Ok(text), Ok(expected)) => assert_eq!(text, expected, "{name}"),
            (Err(error), Err(expected)) => {
                let error = format!("{error:#}");
                assert!(
                    error.contains(expected),
                    "{name}: expected {expected:?} in:\n{error}"
                );
            }
            (text, _) => panic!("{name}: expected {expected:?}, got {text:?}"),
        }
    }
    for dir in [root, &outside] {
        std::fs::remove_dir_all(dir).unwrap();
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
        "declare module \"gve/math\" {",
        "export function tex(",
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
