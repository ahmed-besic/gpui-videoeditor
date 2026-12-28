/** Typesets LaTeX with MathJax and turns what it draws into outlines. */

import { typeset } from "./mathjax.js";

/** A quadratic Bézier curve: start, control and end, as x and y. A straight line has its control in the middle. */
export type Quad = [number, number, number, number, number, number];

/** One symbol, or one line (a fraction's bar, a root's roof). */
export type Glyph = {
  /** Its name: the character it shows (`x`, `+`, `∑`), `line`, or the `name` of the `\class{name}{…}` around it. */
  part: string;
  contours: Quad[][];
  /** The middle of its box. */
  x: number;
  y: number;
};

/** Options of `tex`. */
export type TexOptions = {
  /** Where the equation's middle is (its left edge with `align: "left"`). Default 0. */
  x?: number;
  /** Where its baseline is. Default 0. */
  y?: number;
  /** Font size in px. Default 96. */
  size?: number;
  align?: "center" | "left";
};

/** An element as MathJax's SVG output makes them. */
type Shape = { kind: string; attributes: Record<string, unknown>; children: Shape[]; value?: string };
type Place = (x: number, y: number) => [number, number];

/** What MathJax's stylesheet draws table lines and frames with. */
const TABLE_LINE = 70;

/** The result of `make` for `key`, kept: scenes ask for the same equations every frame. */
function cached<T>(cache: Map<string, T>, key: string, make: () => T): T {
  let value = cache.get(key);
  if (value === undefined) {
    if (cache.size >= 512) cache.clear();
    cache.set(key, (value = make()));
  }
  return value;
}
/** Equations as MathJax sets them, which takes far longer than placing one. */
const equations = new Map<string, Shape>();
const placed = new Map<string, Glyph[]>();

/**
 * Typesets a LaTeX equation (with the `amsmath` commands) as glyphs to draw with `<Write>` and
 * `<Morph>`, in the coordinates of the `<svg>` around them. The same call returns the same
 * glyphs, so call it anywhere. Throws on invalid LaTeX, and on characters the maths font lacks.
 * @example
 * const euler = tex(String.raw`e^{i\pi} + 1 = 0`, { x: 960, y: 560, size: 120 })
 */
export function tex(source: string, options: TexOptions = {}): Glyph[] {
  const { x = 0, y = 0, size = 96, align = "center" } = options;
  return cached(placed, JSON.stringify([source, x, y, size, align]), () => outlines(source, x, y, size, align));
}

function outlines(source: string, x: number, y: number, size: number, align: "center" | "left"): Glyph[] {
  let root: Shape;
  try {
    root = cached(equations, source, () => typeset(source));
  } catch (error) {
    throw new Error(`tex(${JSON.stringify(source)}): ${error instanceof Error ? error.message : (error as { message?: string }).message ?? error}`);
  }
  // An equation with a number spans the page, which has no width here.
  if (!root.attributes.viewBox) throw new Error(`tex(${JSON.stringify(source)}): \\tag isn't supported; draw the number as text next to the equation`);
  const width = numbers(root.attributes.viewBox)[2]!;
  const k = size / 1000;
  const left = align === "center" ? x - (width * k) / 2 : x;
  const glyphs: Glyph[] = [];

  const add = (name: string, contours: Quad[][]) => {
    const points = contours.flat();
    if (points.length === 0) return;
    const xs = points.flatMap((q) => [q[0], q[4]]), ys = points.flatMap((q) => [q[1], q[5]]);
    glyphs.push({ part: name, contours, x: middle(xs), y: middle(ys) });
  };
  const walk = (shape: Shape, place: Place, named: string) => {
    const { kind, attributes: a, children } = shape;
    for (const [, op, args] of String(a.transform ?? "").matchAll(/(translate|scale|rotate)\(([^)]*)\)/g)) {
      const [p = 0, q, r = 0] = numbers(args);
      const outer = place;
      if (op === "translate") place = (x, y) => outer(x + p, y + (q ?? 0));
      else if (op === "scale") place = (x, y) => outer(x * p, y * (q ?? p));
      else {
        const [cos, sin, cx] = [Math.cos((p * Math.PI) / 180), Math.sin((p * Math.PI) / 180), q ?? 0];
        place = (x, y) => outer(cx + (x - cx) * cos - (y - r) * sin, r + (x - cx) * sin + (y - r) * cos);
      }
    }
    const n = (name: string) => Number(a[name] ?? 0);
    if (kind === "g" && a.class) named = String(a.class).trim();
    if (kind === "path") add(named || (a["data-c"] ? character(a["data-c"]) : "line"), parsePath(String(a.d ?? ""), place));
    if (kind === "rect") {
      const box = [n("x"), n("y"), n("width"), n("height")] as const;
      const line = a["data-frame"] ? TABLE_LINE : a.fill === "none" ? n("stroke-width") : 0;
      add(named || "line", line ? [rectangle(place, ...box, line / 2), rectangle(place, ...box, -line / 2).reverse().map(reversed)] : [rectangle(place, ...box)]);
    }
    if (kind === "line") {
      add(named || "line", [stroke(place, n("x1"), n("y1"), n("x2"), n("y2"), (a["data-line"] ? TABLE_LINE : n("stroke-width")) / 2)]);
    }
    if (kind === "text") {
      throw new Error(`tex(${JSON.stringify(source)}): the maths font has no "${children[0]?.value}"; draw it as text next to the equation`);
    }
    if (kind === "svg" && shape !== root) {
      // The stretched middle of a tall bracket or a wide brace: a bar, cut to its own viewBox.
      const [vx, vy, vw, vh] = numbers(a.viewBox) as [number, number, number, number];
      const outer = place;
      const within = (v: number, from: number, length: number) => Math.min(Math.max(v, from), from + length) - from;
      place = (x, y) => outer(n("x") + (within(x, vx, vw) * n("width")) / vw, n("y") + (within(y, vy, vh) * n("height")) / vh);
    }
    for (const child of children ?? []) walk(child, place, named);
  };
  walk(root, (px, py) => [left + px * k, y + py * k], "");
  return glyphs;
}

const numbers = (text: unknown): number[] => (String(text).match(/-?[\d.]+(?:e-?\d+)?/g) ?? []).map(Number);
const middle = (values: number[]): number => (Math.min(...values) + Math.max(...values)) / 2;
/** The character of a code point in hex, without its maths style: 𝑥 is x (and ℎ, which sits apart from the rest, h). */
function character(hex: unknown): string {
  const code = parseInt(String(hex), 16) || 32;
  const styled = (code >= 0x1d400 && code <= 0x1d7ff) || code === 0x210e;
  return styled ? String.fromCodePoint(code).normalize("NFKC") : String.fromCodePoint(code);
}
const reversed = ([a, b, c, d, e, f]: Quad): Quad => [e, f, c, d, a, b];

/** A box as one contour, `grow` larger on every side. */
function rectangle(place: Place, x: number, y: number, w: number, h: number, grow = 0): Quad[] {
  const [l, t, r, b] = [x - grow, y - grow, x + w + grow, y + h + grow];
  return polygon([place(l, t), place(r, t), place(r, b), place(l, b)]);
}

/** A line that reaches `half` to either side. */
function stroke(place: Place, x1: number, y1: number, x2: number, y2: number, half: number): Quad[] {
  const length = Math.hypot(x2 - x1, y2 - y1) || 1;
  const dx = ((x2 - x1) / length) * half, dy = ((y2 - y1) / length) * half;
  return polygon([place(x1 + dy, y1 - dx), place(x2 + dy, y2 - dx), place(x2 - dy, y2 + dx), place(x1 - dy, y1 + dx)]);
}

const polygon = (corners: [number, number][]): Quad[] => corners.map((from, i) => straight(from, corners[(i + 1) % corners.length]!));

const straight = ([x, y]: [number, number], [ex, ey]: [number, number]): Quad => [x, y, (x + ex) / 2, (y + ey) / 2, ex, ey];

/** The contours of a path in the commands MathJax uses. */
function parsePath(d: string, place: Place): Quad[][] {
  const contours: Quad[][] = [];
  let now: Quad[] = [];
  // The point reached, the contour's start, and the last control point.
  let x = 0, y = 0, sx = 0, sy = 0, cx = 0, cy = 0;
  const curve = (qx: number, qy: number, ex: number, ey: number) => {
    now.push([...place(x, y), ...place(qx, qy), ...place(ex, ey)]);
    [cx, cy, x, y] = [qx, qy, ex, ey];
  };
  const line = (ex: number, ey: number) => {
    if (ex !== x || ey !== y) now.push(straight(place(x, y), place(ex, ey)));
    [cx, cy, x, y] = [ex, ey, ex, ey];
  };
  for (const [, op, args] of d.matchAll(/([MLlHVQTZ])([^MLlHVQTZ]*)/g)) {
    const n = numbers(args);
    if (op === "M") {
      contours.push((now = []));
      [x, y] = [sx, sy] = [cx, cy] = [n[0]!, n[1]!];
    }
    if (op === "L") for (let i = 0; i < n.length; i += 2) line(n[i]!, n[i + 1]!);
    if (op === "l") for (let i = 0; i < n.length; i += 2) line(x + n[i]!, y + n[i + 1]!);
    if (op === "H") for (const v of n) line(v, y);
    if (op === "V") for (const v of n) line(x, v);
    if (op === "Q") for (let i = 0; i < n.length; i += 4) curve(n[i]!, n[i + 1]!, n[i + 2]!, n[i + 3]!);
    if (op === "T") for (let i = 0; i < n.length; i += 2) curve(2 * x - cx, 2 * y - cy, n[i]!, n[i + 1]!);
    if (op === "Z") line(sx, sy);
  }
  return contours.filter((contour) => contour.length > 0);
}

const f = (n: number): string => n.toFixed(2);
/** @internal */
export const contourPath = (contour: Quad[]): string =>
  `M${f(contour[0]![0])} ${f(contour[0]![1])}` + contour.map((q) => `Q${f(q[2])} ${f(q[3])} ${f(q[4])} ${f(q[5])}`).join("") + "Z";

const paths = new WeakMap<Glyph, string>();

/** A glyph's outline as the `d` of a `<path>`, to draw it your own way. */
export function glyphPath(glyph: Glyph): string {
  let d = paths.get(glyph);
  if (d === undefined) paths.set(glyph, (d = glyph.contours.map(contourPath).join("")));
  return d;
}

/**
 * The outline `p` of the way from `a` to `b` on a shallow arc, so that symbols which cross don't
 * run through each other. In hundredths of a px: whole numbers are far cheaper to write out.
 * `undefined` if the two aren't the same shape, at any size.
 * @internal
 */
export function between(a: Glyph, b: Glyph, p: number): string | undefined {
  if (a.contours.length !== b.contours.length || a.contours.some((c, i) => c.length !== b.contours[i]!.length)) return undefined;
  const lift = arc(a, b, p);
  let d = "";
  for (let i = 0; i < b.contours.length; i++) {
    const from = a.contours[i]!, to = b.contours[i]!;
    for (let j = 0; j < to.length; j++) {
      const s = from[j]!, e = to[j]!;
      const at = (k: number) => Math.round((s[k]! + (e[k]! - s[k]!) * p - (k % 2 ? lift : 0)) * 100);
      if (j === 0) d += `M${at(0)} ${at(1)}`;
      d += `Q${at(2)} ${at(3)} ${at(4)} ${at(5)}`;
    }
    d += "Z";
  }
  return d;
}

/** How far above the straight line a glyph is, `p` of the way from `a` to `b`. @internal */
export const arc = (a: Glyph, b: Glyph, p: number): number => Math.sin(Math.PI * p) * Math.min(40, Math.abs(b.x - a.x) * 0.08);

/**
 * Which glyphs of `from` become which of `to`: those of each pair of names, then those with the
 * same name. As many on both sides pair up in reading order, otherwise the nearest do. A glyph of
 * `to` can be what several of `from` become, when `pairs` say so.
 * @internal
 */
export function match(from: Glyph[], to: Glyph[], pairs: readonly (readonly [string, string])[] = []): { moving: [Glyph, Glyph][]; leaving: Glyph[]; arriving: Glyph[] } {
  const moving: [Glyph, Glyph][] = [];
  const left = new Set<Glyph>(), reached = new Set<Glyph>();
  const pair = (sources: Glyph[], targets: Glyph[]) => {
    if (sources.length === targets.length) return void sources.forEach((a, i) => moving.push([a, targets[i]!]));
    const distance = ([a, b]: [Glyph, Glyph]) => Math.hypot(a.x - b.x, a.y - b.y);
    const near = sources.flatMap((a) => targets.map((b): [Glyph, Glyph] => [a, b])).sort((p, q) => distance(p) - distance(q));
    const taken = new Set<Glyph>();
    for (const [a, b] of near) {
      if (taken.has(a) || taken.has(b)) continue;
      taken.add(a).add(b);
      moving.push([a, b]);
    }
  };
  const settle = () => moving.forEach(([a, b]) => (left.add(a), reached.add(b)));
  for (const [a, b] of pairs) {
    const sources = from.filter((g) => g.part === a), targets = to.filter((g) => g.part === b);
    if (sources.length === 0 || targets.length === 0) {
      throw new Error(`<Morph pairs>: no part "${sources.length === 0 ? a : b}" in ${sources.length === 0 ? "from" : "to"}`);
    }
    pair(sources, targets);
  }
  settle();
  for (const name of new Set(from.map((g) => g.part))) {
    pair(from.filter((g) => g.part === name && !left.has(g)), to.filter((g) => g.part === name && !reached.has(g)));
  }
  settle();
  return { moving, leaving: from.filter((g) => !left.has(g)), arriving: to.filter((g) => !reached.has(g)) };
}
