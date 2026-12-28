import assert from "node:assert/strict";
import { test } from "node:test";

import { between, glyphPath, match, tex } from "./tex.ts";
import type { Glyph } from "./tex.ts";

const parts = (glyphs: Glyph[]): string => glyphs.map((g) => g.part).join(" ");
const box = (glyphs: Glyph[]) => {
  const q = glyphs.flatMap((g) => g.contours.flat());
  const xs = q.flatMap((c) => [c[0], c[4]]), ys = q.flatMap((c) => [c[1], c[5]]);
  return { left: Math.min(...xs), right: Math.max(...xs), top: Math.min(...ys), bottom: Math.max(...ys) };
};

test("glyphs are named after their character, or the class around them", () => {
  assert.equal(parts(tex("x + 2y")), "x + 2 y");
  assert.equal(parts(tex(String.raw`\frac{a}{b}`)), "a b line");
  assert.equal(parts(tex(String.raw`\class{term}{2x} + 1`)), "term term + 1");
  assert.equal(parts(tex(String.raw`h \ell \dot{x} \iint`)), "h ℓ x ˙ ∬");
});

test("an equation is centred on x and stands on y, at its size", () => {
  const at = box(tex("H", { x: 500, y: 300, size: 100 }));
  assert.ok(Math.abs((at.left + at.right) / 2 - 500) < 3, JSON.stringify(at));
  assert.equal(at.bottom, 300);
  assert.ok(Math.abs(at.top - 231.7) < 0.1, "a capital is 0.683 em high");
  assert.ok(Math.abs(box(tex("H", { x: 500, size: 100, align: "left" })).left - 500) < 5);
});

test("fraction bars, frames and stretched brackets are drawn where MathJax puts them", () => {
  const size = 1000; // MathJax's own units
  const fraction = tex(String.raw`\frac{a}{b}`, { size });
  const [a, b, bar] = fraction as [Glyph, Glyph, Glyph];
  assert.ok(a.y < bar.y && bar.y < b.y);
  assert.equal(box([bar]).bottom - box([bar]).top, 60);
  const frame = tex(String.raw`\boxed{x}`, { size }).find((g) => g.part === "line")!;
  assert.equal(frame.contours.length, 2, "hollow");
  // A strike runs from corner to corner, about as thick as a fraction's bar.
  const strike = tex(String.raw`\cancel{x}`, { size }).find((g) => g.part === "line")!;
  const [x0, y0, , , x1, y1] = strike.contours[0]![0]!, [, , , , x2, y2] = strike.contours[0]![1]!;
  assert.ok(Math.abs(y1 - y0) > 300 && Math.abs(x1 - x0) > 300);
  assert.ok(Math.abs(Math.hypot(x2 - x1, y2 - y1) - 67) < 1, `${Math.hypot(x2 - x1, y2 - y1)} thick`);
  // The arrow of \cancelto points up and right, at what the term goes to.
  const arrow = tex(String.raw`\cancelto{0}{x}`, { size }), shaft = box(arrow.filter((g) => g.part === "line")), zero = arrow.find((g) => g.part === "0")!;
  const tip = arrow.find((g) => g.part === "line")!.contours[0]![0]!;
  assert.ok(Math.abs(tip[0] - shaft.right) < 1 && Math.abs(tip[1] - shaft.top) < 1, "its tip is its top right corner");
  assert.ok(zero.x > shaft.right && Math.abs(zero.y - shaft.top) < 400);
  // The middle of a tall bracket is cut to the gap between its ends.
  const bracket = tex(String.raw`\left(\begin{matrix}1\\2\\3\\4\\5\\6\end{matrix}\right.`, { size }).filter((g) => "⎛⎜⎝".includes(g.part));
  assert.equal(parts(bracket), "⎛ ⎝ ⎜");
  const [top, bottom, middle] = bracket.map((g) => box([g])) as [ReturnType<typeof box>, ReturnType<typeof box>, ReturnType<typeof box>];
  for (const overlap of [top.bottom - middle.top, middle.bottom - bottom.top]) assert.ok(overlap > 0 && overlap <= 100, `overlaps by ${overlap}`);
});

test("invalid LaTeX and characters the font lacks throw with the reason", () => {
  assert.throws(() => tex(String.raw`\frac{1}{`), /Missing close brace/);
  assert.throws(() => tex(String.raw`\foo`), /Undefined control sequence \\foo/);
  assert.throws(() => tex(String.raw`\text{漢}`), /no "漢"/);
  assert.throws(() => tex(String.raw`E = mc^2 \tag{1}`), /\\tag isn't supported/);
});

test("what one equation defines doesn't reach the next, so frames can come in any order", () => {
  const plain = parts(tex(String.raw`\pi + 1`));
  assert.equal(parts(tex(String.raw`\renewcommand{\pi}{x}\pi`)), "x");
  assert.equal(parts(tex(String.raw`\pi + 1`, { x: 1 })), plain);
  tex(String.raw`\newcommand{\v}{x}\v`);
  assert.throws(() => tex(String.raw`\v`), /Undefined control sequence/);
  for (const x of [1, 2]) tex(String.raw`x\label{a}`, { x });
});

test("symbols of the same name pair up: in order, or the nearest when there are more on one side", () => {
  const from = tex(String.raw`\frac{(x+h)^2 - x^2}{h}`), to = tex(String.raw`\frac{2xh + h^2}{h}`);
  const { moving, leaving, arriving } = match(from, to);
  const under = (glyphs: Glyph[]) => glyphs.filter((g) => g.part === "h").at(-1)!;
  assert.ok(moving.some(([a, b]) => a === under(from) && b === under(to)), "the denominator stays");
  assert.equal(parts(leaving), "( ) − x");
  assert.equal(parts(arriving), "h");
  assert.deepEqual(match(tex("a b"), tex("b a")).moving.map(([a, b]) => a.part + b.part), ["aa", "bb"]);
});

test("pairs join parts of other names, several into one if they say so", () => {
  const { moving, leaving, arriving } = match(tex("y + z"), tex("f"), [["y", "f"], ["z", "f"]]);
  assert.deepEqual(moving.map(([a, b]) => a.part + b.part), ["yf", "zf"]);
  assert.deepEqual([parts(leaving), parts(arriving)], ["+", ""]);
  assert.throws(() => match(tex("y"), tex("f"), [["q", "f"]]), /no part "q" in from/);
});

test("a glyph on its way is between its places, and only turns into its own shape", () => {
  const [a] = tex("x", { x: 0 }) as [Glyph], [b] = tex("x", { x: 100, size: 192 }) as [Glyph], [y] = tex("y") as [Glyph];
  const start = (d: string, unit: number) => d.match(/-?[\d.]+/g)!.slice(0, 2).map((n) => Number(n) * unit);
  const near = (p: number, end: Glyph) => start(between(a, b, p)!, 0.01).forEach((v, i) => assert.ok(Math.abs(v - start(glyphPath(end), 1)[i]!) < 0.011));
  near(0, a);
  near(1, b);
  assert.equal(between(a, y, 0.5), undefined);
});
