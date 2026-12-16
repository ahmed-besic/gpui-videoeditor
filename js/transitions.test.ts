import assert from "node:assert/strict";
import { test } from "node:test";

import { jsx, render, useFrame } from "./jsx-runtime.ts";
import type { Child, Component, Node } from "./jsx-runtime.ts";
import { Sequence } from "./time.ts";
import { cube, fade, flip, linearTiming, slide, springTiming, Transition, TransitionSeries, wipe, zoom } from "./transitions.ts";
import type { TransitionLayer, TransitionPresentation } from "./transitions.ts";
import type { SpringConfig } from "./animation.ts";

const video = { width: 1920, height: 1080, fps: 30, duration: 10 };
const frameAt = (t: number, children: Child): Node => JSON.parse(JSON.stringify(render(() => children, t, video)));
const text = (node: Node): string => (typeof node === "string" ? node : node.children.map(text).join(""));
const childrenOf = (node: Node): Node[] => (typeof node === "string" ? [] : node.children);
const Label = (name: string): Component => () => `${name}${useFrame()} `;
/** Rounds away float noise so layers compare exactly. */
const round = (layer: TransitionLayer): unknown =>
  JSON.parse(JSON.stringify(layer, (_, v) => (typeof v === "number" ? Math.round(v * 1e9) / 1e9 : v)));

// A (1s) –0.5s fade– B (2s) –0.3s slide– C (1s): 4s of scenes overlapping into 3.2s.
const series = jsx(TransitionSeries, {
  children: [
    jsx(TransitionSeries.Sequence, { duration: 1, name: "A", children: jsx(Label("A"), {}) }),
    jsx(TransitionSeries.Transition, { presentation: fade(), timing: linearTiming({ duration: 0.5 }) }),
    jsx(TransitionSeries.Sequence, { duration: 2, name: "B", children: jsx(Label("B"), {}) }),
    jsx(TransitionSeries.Transition, { presentation: slide({ mode: "cover" }), timing: linearTiming({ duration: 0.3 }) }),
    jsx(TransitionSeries.Sequence, { duration: 1, name: "C", children: jsx(Label("C"), {}) }),
  ],
});

test("TransitionSeries overlaps neighbours by each transition's duration", () => {
  const markers = childrenOf(frameAt(0, series)).map((node) => (typeof node === "string" ? node : node.props));
  assert.deepEqual(markers, [
    { name: "A", from: 0, duration: 1 },
    { name: "B", from: 0.5, duration: 2 },
    { name: "C", from: 2.5 - 0.3, duration: 1 },
  ]);
});

test("both scenes render during a transition, and edges land on the right frame despite float noise", () => {
  const cases: [number, string][] = [
    [14, "A14 "],
    [15, "A15 B0 "], // the fade starts
    [29, "A29 B14 "],
    [30, "B15 "], // A is gone
    [66, "B51 C0 "], // 2.2s = 2.5 - 0.3, computed with float noise
    [74, "B59 C8 "],
    [75, "C9 "],
    [95, "C29 "],
    [96, ""], // 3.2s: the end
  ];
  for (const [frame, expected] of cases) assert.equal(text(frameAt(frame / video.fps, series)), expected, `frame ${frame}`);
});

test("the entering scene's layer follows the timing, then goes away", () => {
  const sequenceB = (t: number): Node => childrenOf(frameAt(t, series))[1]!;
  const outer = (t: number): unknown => {
    const [layer] = childrenOf(sequenceB(t));
    return typeof layer === "string" ? layer : layer?.props;
  };
  assert.deepEqual(outer(0.5), { class: "absolute inset-0", style: { opacity: 0 } });
  assert.deepEqual(outer(0.75), { class: "absolute inset-0", style: { opacity: 0.5 } });
  // After the transition, only the content box is left.
  assert.deepEqual(outer(1), { class: "absolute inset-0" });
  // B exits under C's covering slide: its exiting layer is the identity.
  assert.deepEqual(outer(2.35), { class: "absolute inset-0" });
});

test("presentations at progress 0, 0.5 and 1", () => {
  const cases: [string, TransitionPresentation, "entering" | "exiting", [unknown, unknown, unknown]][] = [
    ["fade in", fade(), "entering", [{ style: { opacity: 0 } }, { style: { opacity: 0.5 } }, { style: { opacity: 1 } }]],
    ["fade out", fade(), "exiting", [{}, {}, {}]],
    ["fade out the exiting scene", fade({ shouldFadeOutExitingScene: true }), "exiting", [{ style: { opacity: 1 } }, { style: { opacity: 0.5 } }, { style: { opacity: 0 } }]],
    ["slide in", slide(), "entering", [{ style: { x: "-100%" } }, { style: { x: "-50%" } }, { style: { x: "0%" } }]],
    ["slide from bottom", slide({ direction: "from-bottom" }), "entering", [{ style: { y: "100%" } }, { style: { y: "50%" } }, { style: { y: "0%" } }]],
    ["slide pushes out", slide({ direction: "from-right" }), "exiting", [{ style: { x: "0%" } }, { style: { x: "-50%" } }, { style: { x: "-100%" } }]],
    ["slide covers in", slide({ mode: "cover" }), "entering", [{ style: { x: "-100%" } }, { style: { x: "-50%" } }, { style: { x: "0%" } }]],
    ["slide covers out", slide({ mode: "cover" }), "exiting", [{}, {}, {}]],
    [
      "wipe in",
      wipe({ direction: "from-left" }),
      "entering",
      [
        { clip: { x: "-100%" }, style: { x: "100%" } },
        { clip: { x: "-50%" }, style: { x: "50%" } },
        { clip: { x: "0%" }, style: { x: "0%" } },
      ],
    ],
    ["wipe from top", wipe({ direction: "from-top" }), "entering", [{ clip: { y: "-100%" }, style: { y: "100%" } }, { clip: { y: "-50%" }, style: { y: "50%" } }, { clip: { y: "0%" }, style: { y: "0%" } }]],
    ["zoom in", zoom(), "entering", [{ style: { scale: 0.8, opacity: 0 } }, { style: { scale: 0.9, opacity: 0.5 } }, { style: { scale: 1, opacity: 1 } }]],
    ["zoom out", zoom({ to: 2 }), "exiting", [{ style: { scale: 1 } }, { style: { scale: 1.5 } }, { style: { scale: 2 } }]],
    // At the midpoint the card is edge-on; each face hides while it's turned away.
    ["flip in", flip(), "entering", [-180, -90, 0].map((rotateY) => ({ perspective: 1000, style: { rotateY, backfaceVisibility: "hidden" } }))],
    ["flip out", flip({ direction: "from-top" }), "exiting", [0, -90, -180].map((rotateX) => ({ perspective: 1000, style: { rotateX, backfaceVisibility: "hidden" } }))],
    // The faces stay a right angle apart, hinged at the edge they share as it slides across.
    [
      "cube in",
      cube(),
      "entering",
      [
        { perspective: 1000, style: { x: "100%", originX: 0, rotateY: 90, backfaceVisibility: "hidden" } },
        { perspective: 1000, style: { x: "50%", originX: 0, rotateY: 45, backfaceVisibility: "hidden" } },
        { perspective: 1000, style: { x: "0%", originX: 0, rotateY: 0, backfaceVisibility: "hidden" } },
      ],
    ],
    [
      "cube out from bottom",
      cube({ direction: "from-bottom", perspective: 800 }),
      "exiting",
      [
        { perspective: 800, style: { y: "0%", originY: 1, rotateX: 0, backfaceVisibility: "hidden" } },
        { perspective: 800, style: { y: "-50%", originY: 1, rotateX: 45, backfaceVisibility: "hidden" } },
        { perspective: 800, style: { y: "-100%", originY: 1, rotateX: 90, backfaceVisibility: "hidden" } },
      ],
    ],
  ];
  for (const [name, presentation, phase, expected] of cases) {
    assert.deepEqual([0, 0.5, 1].map((p) => round(presentation(p, phase))), expected, name);
  }
});

test("springTiming lasts as long as Remotion's measureSpring, starts at 0 and ends exactly at 1", () => {
  // Frame counts from Remotion 4.0.200's `measureSpring({ fps, config })`, run in Node.
  const cases: [SpringConfig, number, number][] = [
    [{}, 30, 28],
    [{}, 60, 56],
    [{ damping: 200 }, 30, 23],
    [{ damping: 5 }, 30, 62],
    [{ damping: 5, overshootClamping: true }, 30, 62],
    [{ damping: 12, stiffness: 200 }, 60, 51],
  ];
  for (const [config, fps, frames] of cases) {
    const name = `${JSON.stringify(config)} at ${fps} fps`;
    assert.equal(springTiming({ config }).getDuration(fps), frames / fps, name);
    for (const { getDuration, getProgress } of [springTiming({ config }), springTiming({ config, duration: 0.4 })]) {
      assert.equal(getProgress(0, fps), 0, name);
      assert.equal(getProgress(getDuration(fps), fps), 1, name);
    }
  }
  assert.throws(() => springTiming({ config: { damping: 0 } }), /never settles/);
});

test("TransitionSeries rejects misplaced or oversized transitions", () => {
  const seq = (duration: number) => jsx(TransitionSeries.Sequence, { duration });
  const change = (duration: number) => jsx(TransitionSeries.Transition, { timing: linearTiming({ duration }) });
  const cases: [string, Child[], RegExp][] = [
    ["first", [change(0.5), seq(1)], /between two/],
    ["last", [seq(1), change(0.5)], /between two/],
    ["two in a row", [seq(1), change(0.2), change(0.2), seq(1)], /between two/],
    ["longer than a neighbour", [seq(1), change(1.5), seq(2)], /lasts 1s, shorter than its transitions \(0s in \+ 1.5s out\)/],
    // A(2) –1.5– B(2) –1.5– C(2) would show A, B and C at once around t = 1.2.
    ["middle scene shorter than both transitions", [seq(2), change(1.5), seq(2), change(1.5), seq(2)], /lasts 2s, shorter than its transitions \(1.5s in \+ 1.5s out\)/],
    ["not a step", [seq(1), jsx("div", {})], /children must be/],
  ];
  for (const [name, children, error] of cases) assert.throws(() => frameAt(0, jsx(TransitionSeries, { children })), error, name);
});

test("<Transition> plays `in` as its sequence starts and `out` backwards as it ends", () => {
  const element = jsx(Sequence, {
    from: 1,
    duration: 2,
    children: jsx(Transition, { in: fade(), out: slide(), class: "card", children: "Hi" }),
  });
  const box = (t: number): unknown => {
    const [div] = childrenOf(frameAt(t, element));
    return typeof div === "string" ? div : div?.props;
  };
  assert.deepEqual(box(1), { class: "card", style: { opacity: 0 } });
  assert.deepEqual(box(1.25), { class: "card", style: { opacity: 0.5 } });
  assert.deepEqual(box(2), { class: "card", style: {} });
  assert.deepEqual(box(2.75), { class: "card", style: { x: "-50%" } });
  // A wipe keeps its inner box for the whole sequence, so the layout never jumps.
  const wiped = (t: number): Node =>
    childrenOf(frameAt(t, jsx(Sequence, { duration: 2, children: jsx(Transition, { in: wipe(), children: "Hi" }) })))[0]!;
  assert.deepEqual(wiped(0.25), {
    type: "div",
    props: { class: "overflow-hidden", style: { x: "-50%" } },
    children: [{ type: "div", props: { style: { x: "50%" } }, children: ["Hi"] }],
  });
  assert.deepEqual(wiped(1), { type: "div", props: { class: "overflow-hidden", style: {} }, children: [{ type: "div", props: {}, children: ["Hi"] }] });
});
