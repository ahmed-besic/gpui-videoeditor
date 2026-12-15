import assert from "node:assert/strict";
import { test } from "node:test";

import { axisLabels, formatAs, formatNumber, rollPieces, scaleLinear, ticks } from "./numbers.ts";

test("ticks are nice round steps that cover the data", () => {
  const cases: [number, number, number, number[]][] = [
    [0, 87, 5, [0, 20, 40, 60, 80, 100]],
    [0, 1, 5, [0, 0.2, 0.4, 0.6, 0.8, 1]],
    [-12, 31, 4, [-20, -10, 0, 10, 20, 30, 40]],
    [0.1, 0.3, 2, [0.1, 0.2, 0.3]], // float noise rounded away
    [0, 0, 5, [0, 0.2, 0.4, 0.6, 0.8, 1]], // flat data still gets an axis
  ];
  for (const [min, max, count, expected] of cases) assert.deepEqual(ticks(min, max, count), expected, `${min}..${max}`);
});

test("scaleLinear maps a domain onto a range, inverted ranges included", () => {
  const y = scaleLinear([0, 100], [400, 0]);
  assert.deepEqual([0, 25, 100].map(y), [400, 300, 0]);
});

test("formatNumber groups, rounds, signs and compacts", () => {
  const cases: [number, Parameters<typeof formatNumber>[1], string][] = [
    [1234567, {}, "1,234,567"],
    [1234.5, { decimals: 2, prefix: "$" }, "$1,234.50"],
    [-1234, { prefix: "$" }, "-$1,234"],
    [-0.04, { decimals: 1, suffix: "%" }, "0.0%"], // no "-0.0"
    [2_400_000, { compact: true }, "2.4M"],
    [999_999, { compact: true }, "1M"], // rounds into the next unit
    [950, { compact: true }, "950"],
    [12345, { separator: "" }, "12345"],
  ];
  for (const [value, options, expected] of cases) assert.equal(formatNumber(value, options), expected);
});

test("formatAs keeps the target's unit and decimal count while counting", () => {
  const cases: [number, number, Parameters<typeof formatAs>[2], string][] = [
    [543_210, 823_000, { compact: true, prefix: "$" }, "$543K"], // not "$543.2K"
    [711_900, 2_500_000, { compact: true }, "0.7M"], // not "711.9K"
    [12.3, 100, { decimals: 1, suffix: "%" }, "12.3%"],
  ];
  for (const [value, target, options, expected] of cases) assert.equal(formatAs(value, target, options), expected);
});

test("axisLabels share a unit and enough decimals to tell ticks apart", () => {
  assert.deepEqual(axisLabels([0, 0.5, 1, 1.5, 2], { suffix: "%" }), ["0.0%", "0.5%", "1.0%", "1.5%", "2.0%"]);
  assert.deepEqual(axisLabels([0, 1e6, 2e6], { compact: true, prefix: "$" }), ["$0M", "$1M", "$2M"]);
  assert.deepEqual(axisLabels([0, 20, 40]), ["0", "20", "40"]);
});

test("rollPieces carries each digit only while the one below rolls from 9 to 0", () => {
  const digits = (value: number, range: [number, number]): string =>
    rollPieces(value, range)
      .map((p) => ("digit" in p ? `${Number(p.digit.toFixed(3))}@${Number(p.visible.toFixed(3))}` : p.text))
      .join(" ");
  const cases: [number, [number, number], string][] = [
    [9.5, [0, 100], "0@0 0.5@0.5 9.5@1"], // 0.95 of a tens step: the tens carry half-way, fading in
    [10, [0, 100], "0@0 1@1 0@1"], // a whole step: exact digits
    [10.5, [0, 100], "0@0 1@1 0.5@1"], // past it: only the ones move
    [15, [0, 100], "0@0 1@1 5@1"],
    [99.5, [0, 1000], "0@0 , 0.5@0.5 9.5@1 9.5@1"], // a carry ripples through every 9
    [1234, [0, 1234], "1@1 , 2@1 3@1 4@1"], // the final value lands exactly
    [995, [1000, 990], "0@0 , 9@1 9@1 5@1"], // counting down: the same positions, so digits roll down
  ];
  for (const [value, range, expected] of cases) assert.equal(digits(value, range), expected, `${value}`);
});
