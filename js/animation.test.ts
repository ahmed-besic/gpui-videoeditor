import assert from "node:assert/strict";
import { test } from "node:test";

import { Easing, interpolate, spring } from "./animation.ts";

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
  for (const damping of [5, 20, 40]) {
    assert.ok(Math.abs(spring({ t: 10, from: 10, to: 20, config: { damping } }) - 20) < 1e-3, `damping ${damping}`);
  }
  const fresh = spring({ t: 0.37, config: { damping: 8 } });
  for (let t = 0; t < 2; t += 0.01) spring({ t, config: { damping: 8 } });
  assert.equal(spring({ t: 0.37, config: { damping: 8 } }), fresh);
  // Clamped: rises to `to`, then stays exactly there.
  const clamped = Array.from({ length: 100 }, (_, i) => spring({ t: i / 30, config: { overshootClamping: true } }));
  const reached = clamped.indexOf(1);
  assert.ok(reached > 0 && clamped.slice(reached).every((v) => v === 1), String(clamped));
  assert.ok(clamped.slice(0, reached).every((v) => v < 1));
});
