import assert from "node:assert/strict";
import { test } from "node:test";

import { createElement, jsx, render, useFrame, useTime } from "./jsx-runtime.ts";
import type { Child, Component, Node } from "./jsx-runtime.ts";
import { Loop, Sequence, Series } from "./time.ts";

const video = { width: 1920, height: 1080, fps: 30, duration: 10 };
// The tree as Rust receives it: JSON, so `undefined` props vanish.
const frameAt = (t: number, children: Child): Node => JSON.parse(JSON.stringify(render(() => children, t, video)));
const Clock: Component = () => String(useTime());
const FrameClock: Component = () => `frame ${useFrame()}`;
/** All text in the tree, in order. */
const text = (node: Node): string => (typeof node === "string" ? node : node.children.map(text).join(""));

test("block tags become div, inline tags become span, and children are normalized", () => {
  const tree = frameAt(0, [
    jsx("h1", { className: "text-8xl", children: ["Hi ", 3, false, null, jsx("b", { children: "you" })] }),
  ]);
  assert.deepEqual(tree, {
    type: "div",
    props: { class: "text-8xl" },
    children: ["Hi 3", { type: "span", props: { class: "font-bold" }, children: ["you"] }],
  });
});

test("Sequence shifts time for its subtree and stays as an empty marker while inactive", () => {
  const scene = jsx(Sequence, {
    from: 1,
    duration: 2,
    name: "Outer",
    children: jsx(Sequence, { from: 0.5, name: "Inner", children: jsx(Clock, {}) }),
  });
  // The nested marker is clipped to its parent's window.
  assert.deepEqual(frameAt(2, scene), {
    type: "sequence",
    props: { name: "Outer", from: 1, duration: 2 },
    children: [{ type: "sequence", props: { name: "Inner", from: 1.5, duration: 1.5 }, children: ["0.5"] }],
  });
  assert.deepEqual(frameAt(3, scene), {
    type: "sequence",
    props: { name: "Outer", from: 1, duration: 2 },
    children: [],
  });
});

test("sequence edges land on the right frame despite float noise, and loops honor `times`", () => {
  const at = (frame: number) => frame / video.fps;
  const series = jsx(Series, {
    children: [0.1, 0.2, 0.3].map((duration, i) =>
      jsx(Series.Sequence, { duration, children: jsx("p", { children: [`S${i + 1} `, jsx(FrameClock, {})] }) }),
    ),
  });
  const nested = jsx(Sequence, { from: 0.2, children: jsx(Sequence, { from: 0.1, children: jsx(FrameClock, {}) }) });
  const loop = (props: Record<string, unknown>) => jsx(Loop, { duration: 0.1, ...props, children: jsx(FrameClock, {}) });
  const cases: [string, number, Child, string][] = [
    ["series: frame 9 is S3's first frame", at(9), series, "S3 frame 0"],
    ["series: frame 8 is S2's last frame", at(8), series, "S2 frame 5"],
    ["nested 0.1 inside 0.2 starts at frame 9", at(9), nested, "frame 0"],
    ["loop restarts on frame 9", at(9), loop({}), "frame 0"],
    ["times={0} renders nothing", 0, loop({ times: 0 }), ""],
    ["times={1.5} plays half of the second loop", at(4), loop({ times: 1.5 }), "frame 1"],
    ["times={1.5} ends halfway through it", at(5), loop({ times: 1.5 }), ""],
  ];
  for (const [name, t, scene, expected] of cases) assert.equal(text(frameAt(t, scene)), expected, name);
});

test("createElement handles key after spread, as compiled JSX emits it", () => {
  const props = { class: "card", id: "a" };
  assert.deepEqual(frameAt(0, createElement("div", { ...props, key: "a" }, "x", 1)), {
    type: "div",
    props: { class: "card", id: "a" },
    children: ["x1"],
  });
});

test("Series places sequences back to back, shifted by offsets", () => {
  const tree = frameAt(
    0,
    jsx(Series, {
      children: [
        jsx(Series.Sequence, { duration: 2, name: "A" }),
        jsx(Series.Sequence, { duration: 3, offset: -0.5, name: "B" }),
        jsx(Series.Sequence, { duration: 1, offset: 1, name: "C" }),
      ],
    }),
  );
  assert.ok(typeof tree !== "string");
  const markers = tree.children.map((node) => (typeof node === "string" ? node : node.props));
  assert.deepEqual(markers, [
    { name: "A", from: 0, duration: 2 },
    { name: "B", from: 1.5, duration: 3 },
    { name: "C", from: 5.5, duration: 1 },
  ]);
});

test("svg subtrees serialize to markup with SVG attribute names", () => {
  const tree = frameAt(
    0,
    jsx("svg", {
      viewBox: "0 0 10 10",
      class: "size-20",
      style: { opacity: 0.5 },
      children: [
        jsx("path", { d: "M0 0L10 10", strokeWidth: 2, strokeLinecap: "round" }),
        jsx("circle", { className: "dot", r: 3, fill: "url(#g)" }),
        jsx("text", { children: ["a < b", " & c"] }),
        jsx("use", { xlinkHref: "#dot" }),
      ],
    }),
  );
  assert.deepEqual(tree, {
    type: "svg",
    props: {
      markup:
        '<svg xmlns:xlink="http://www.w3.org/1999/xlink" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">' +
        '<path d="M0 0L10 10" stroke-width="2" stroke-linecap="round"/>' +
        '<circle class="dot" r="3" fill="url(#g)"/>' +
        "<text>a &lt; b &amp; c</text>" +
        '<use xlink:href="#dot"/></svg>',
      class: "size-20",
      style: { opacity: 0.5 },
    },
    children: [],
  });
});

test("svg attributes and text escape each markup character", () => {
  for (const [char, inAttr, inText] of [
    ["&", "&amp;", "&amp;"],
    ["<", "&lt;", "&lt;"],
    [">", "&gt;", "&gt;"],
    ['"', "&quot;", '"'],
  ]) {
    const tree = frameAt(0, jsx("svg", { children: jsx("text", { fontFamily: `${char}a${char}`, children: `${char}b${char}` }) }));
    assert.ok(typeof tree !== "string");
    const text = `<text font-family="${inAttr}a${inAttr}">${inText}b${inText}</text>`;
    assert.equal(tree.props.markup, `<svg xmlns="http://www.w3.org/2000/svg">${text}</svg>`);
  }
});

test("components inside svg render in their time scope, without sequence markers", () => {
  const Dot: Component = () => jsx("circle", { r: useTime() });
  const tree = frameAt(
    1.5,
    jsx("svg", {
      children: [jsx(Sequence, { from: 1, children: jsx(Dot, {}) }), jsx(Loop, { duration: 1, children: jsx(Dot, {}) })],
    }),
  );
  assert.ok(typeof tree !== "string");
  assert.equal(tree.props.markup, '<svg xmlns="http://www.w3.org/2000/svg"><circle r="0.5"/><circle r="0.5"/></svg>');
});

test("video and audio compute media time from local time, trim and speed", () => {
  const tree = frameAt(
    2,
    jsx(Sequence, {
      from: 1,
      name: "Clip",
      children: [
        jsx("video", { src: "demo.mp4", trimStart: 4, playbackRate: 2 }),
        jsx("audio", { src: "music.mp3", volume: 0.5 }),
      ],
    }),
  );
  assert.ok(typeof tree !== "string");
  assert.deepEqual(tree.children, [
    { type: "video", props: { src: "demo.mp4", time: 6, rate: 2, volume: 1, muted: false, key: "/Clip@1/demo.mp4" }, children: [] },
    { type: "audio", props: { src: "music.mp3", time: 1, rate: 1, volume: 0.5, key: "/Clip@1/music.mp3" }, children: [] },
  ]);
});
