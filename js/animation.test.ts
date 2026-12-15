import assert from "node:assert/strict";
import { test } from "node:test";

import { Easing, interpolate, spring } from "./animation.ts";
import type { SpringConfig } from "./animation.ts";

test("interpolate maps, eases and extrapolates like Remotion", () => {
  const cases: [string, number, number[], number[], Parameters<typeof interpolate>[3], number][] = [
    ["inside", 0.5, [0, 1], [0, 100], {}, 50],
    ["second segment", 1.5, [0, 1, 2], [0, 100, 0], {}, 50],
    ["extends right by default", 2, [0, 1], [0, 10], {}, 20],
    ["extends left by default", -1, [0, 1], [0, 10], {}, -10],
    ["clamps right", 2, [0, 1], [0, 10], { extrapolateRight: "clamp" }, 10],
    ["clamps left", -1, [0, 1], [0, 10], { extrapolateLeft: "clamp" }, 0],
    ["identity", 5, [0, 1], [0, 10], { extrapolateRight: "identity" }, 5],
    ["wraps", 1.25, [0, 1], [0, 10], { extrapolateRight: "wrap" }, 2.5],
    ["eases", 0.5, [0, 1], [0, 100], { easing: Easing.quad }, 25],
    ["eases out", 0.5, [0, 1], [0, 100], { easing: Easing.out(Easing.quad) }, 75],
  ];
  for (const [name, input, inputRange, outputRange, options, expected] of cases) {
    assert.ok(Math.abs(interpolate(input, inputRange, outputRange, options) - expected) < 1e-9, name);
  }
});

test("interpolate rejects ranges that don't increase or don't match", () => {
  assert.throws(() => interpolate(0, [1, 0], [0, 1]), /strictly increasing/);
  assert.throws(() => interpolate(0, [0, 1], [0, 1, 2]), /same length/);
});

test("spring starts at rest at `from`, settles at `to`, and depends only on its inputs", () => {
  assert.equal(spring({ t: 0.2, from: 10, to: 20, delay: 0.5 }), 10);
  // Remotion parity. Reference values from Remotion 4.0.200's `spring({ frame, fps: 30, config })`, run in Node.
  const remotion: [string, number, SpringConfig, number][] = [
    ["damping 200 at 0.25 s", 0.25, { damping: 200 }, 0.712703],
    ["damping 200 at 0.5 s", 0.5, { damping: 200 }, 0.959572],
    ["damping 200 at 1 s", 1, { damping: 200 }, 0.999501],
    ["clamped while overshooting (frame 12)", 12 / 30, { damping: 5, overshootClamping: true }, 1],
    ["clamped dips on the return swing (frame 19)", 19 / 30, { damping: 5, overshootClamping: true }, 0.805017],
  ];
  for (const [name, t, config, expected] of remotion) {
    assert.ok(Math.abs(spring({ t, config }) - expected) < 1e-6, name);
  }
  for (const damping of [5, 20, 40]) {
    assert.ok(Math.abs(spring({ t: 10, from: 10, to: 20, config: { damping } }) - 20) < 1e-3, `damping ${damping}`);
  }
  const fresh = spring({ t: 0.37, config: { damping: 8 } });
  for (let t = 0; t < 2; t += 0.01) spring({ t, config: { damping: 8 } });
  assert.equal(spring({ t: 0.37, config: { damping: 8 } }), fresh);
});
