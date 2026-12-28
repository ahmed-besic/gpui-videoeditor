/** Animation helpers. Pure functions: the same inputs always give the same output. */

/** Maps progress in [0, 1] to eased progress (which may overshoot, e.g. `Easing.back`). */
export type EasingFunction = (t: number) => number;

/**
 * What happens outside `inputRange`: `extend` continues the edge segment (default),
 * `clamp` holds the edge value, `identity` returns the input, `wrap` repeats the range.
 */
export type Extrapolate = "extend" | "clamp" | "identity" | "wrap";

/** Options for `interpolate`. */
export type InterpolateOptions = {
  easing?: EasingFunction;
  extrapolateLeft?: Extrapolate;
  extrapolateRight?: Extrapolate;
};

function checkRanges(inputRange: readonly number[], outputLength: number): void {
  if (inputRange.length < 2) throw new Error("inputRange needs at least 2 values");
  if (inputRange.length !== outputLength) {
    throw new Error(`inputRange (${inputRange.length} values) and outputRange (${outputLength}) must be the same length`);
  }
  for (let i = 1; i < inputRange.length; i++) {
    if (!(inputRange[i]! > inputRange[i - 1]!)) {
      throw new Error(`inputRange must be strictly increasing, got [${inputRange.join(", ")}]`);
    }
  }
}

function extrapolate(x: number, min: number, max: number, mode: Extrapolate, edge: number): number {
  switch (mode) {
    case "extend":
    case "identity":
      return x;
    case "clamp":
      return edge;
    case "wrap":
      return ((((x - min) % (max - min)) + (max - min)) % (max - min)) + min;
  }
}

/**
 * Maps `input` from `inputRange` to `outputRange`, piecewise linearly, with optional easing
 * and extrapolation (Remotion-compatible). Ranges must have the same length; inputs must increase.
 * @example
 * const opacity = interpolate(t, [0, 0.5], [0, 1], { extrapolateRight: "clamp" })
 * const x = interpolate(t, [0, 1, 2], [0, 300, 0], { easing: Easing.inOut(Easing.cubic) })
 */
export function interpolate(
  input: number,
  inputRange: readonly number[],
  outputRange: readonly number[],
  options: InterpolateOptions = {},
): number {
  checkRanges(inputRange, outputRange.length);
  const { easing = Easing.linear, extrapolateLeft = "extend", extrapolateRight = "extend" } = options;
  let i = 1;
  while (i < inputRange.length - 1 && inputRange[i]! < input) i++;
  const inMin = inputRange[i - 1]!;
  const inMax = inputRange[i]!;
  const outMin = outputRange[i - 1]!;
  const outMax = outputRange[i]!;
  let x = input;
  if (x < inMin) {
    if (extrapolateLeft === "identity") return x;
    x = extrapolate(x, inMin, inMax, extrapolateLeft, inMin);
  }
  if (x > inMax) {
    if (extrapolateRight === "identity") return x;
    x = extrapolate(x, inMin, inMax, extrapolateRight, inMax);
  }
  if (outMin === outMax) return outMin;
  return outMin + easing((x - inMin) / (inMax - inMin)) * (outMax - outMin);
}

type Rgba = [number, number, number, number];

function parseColor(color: string): Rgba {
  const hex = /^#([0-9a-f]{3,8})$/i.exec(color.trim())?.[1];
  if (hex && [3, 4, 6, 8].includes(hex.length)) {
    const full = hex.length <= 4 ? [...hex].map((c) => c + c).join("") : hex;
    const n = (i: number): number => parseInt(full.slice(i * 2, i * 2 + 2), 16);
    return [n(0), n(1), n(2), full.length === 8 ? n(3) / 255 : 1];
  }
  const rgb = /^rgba?\(([^)]+)\)$/i.exec(color.trim())?.[1];
  if (rgb) {
    const [r = 0, g = 0, b = 0, a = 1] = rgb.split(/[\s,/]+/).filter(Boolean).map(Number);
    if (![r, g, b, a].some(Number.isNaN)) return [r, g, b, a];
  }
  throw new Error(`interpolateColors: unsupported color "${color}" (use #rgb, #rrggbb, #rrggbbaa, rgb() or rgba())`);
}

const hex2 = (n: number): string => Math.round(Math.min(255, Math.max(0, n))).toString(16).padStart(2, "0");

/**
 * Like `interpolate`, for colors (clamped at both ends). Accepts `#rgb`, `#rrggbb`, `#rrggbbaa`,
 * `rgb()` and `rgba()`; returns `#rrggbb`, or `#rrggbbaa` when not opaque.
 * @example const bg = interpolateColors(t, [0, 2], ["#ff0055", "#0055ff"])
 */
export function interpolateColors(input: number, inputRange: readonly number[], outputColors: readonly string[]): string {
  checkRanges(inputRange, outputColors.length);
  const colors = outputColors.map(parseColor);
  const channel = (c: number): number =>
    interpolate(input, inputRange, colors.map((rgba) => rgba[c]!), { extrapolateLeft: "clamp", extrapolateRight: "clamp" });
  const alpha = channel(3);
  return `#${hex2(channel(0))}${hex2(channel(1))}${hex2(channel(2))}${alpha < 1 ? hex2(alpha * 255) : ""}`;
}

/** Physical spring settings (Remotion's defaults: damping 10, mass 1, stiffness 100). */
export type SpringConfig = {
  damping?: number;
  mass?: number;
  stiffness?: number;
  /** Never go past `to` (Remotion's rule: the value is capped at `to`, but may fall back below it). */
  overshootClamping?: boolean;
};

/** Options for `spring`. Times are in seconds. */
export type SpringOptions = {
  /** Current time in seconds, usually `useTime()`. */
  t: number;
  /** Start value. Default 0. */
  from?: number;
  /** Target value. Default 1. */
  to?: number;
  config?: SpringConfig;
  /** Seconds to wait before starting. Default 0. */
  delay?: number;
};

/**
 * A damped spring from `from` to `to`, starting at rest at `delay` seconds. Closed-form,
 * so the value depends only on its inputs.
 * @example
 * const t = useTime()
 * const scale = spring({ t, delay: 0.2, config: { damping: 12 } })
 */
export function spring({ t, from = 0, to = 1, config = {}, delay = 0 }: SpringOptions): number {
  const { damping = 10, mass = 1, stiffness = 100, overshootClamping = false } = config;
  const time = t - delay;
  if (time <= 0) return from;
  const w0 = Math.sqrt(stiffness / mass);
  const zeta = damping / (2 * Math.sqrt(stiffness * mass));
  // Settled: what's left can't be seen, and frames that don't change are only drawn once.
  if (Math.exp(-Math.min(zeta, 1) * w0 * time) * (1 + w0 * time) < 1e-5) return to;
  // Progress of a 0 → 1 spring from rest. Like Remotion, any damping ratio ≥ 1 moves as critically
  // damped, so `damping: 200` is a quick, bounce-free ease rather than a physically overdamped crawl.
  let progress: number;
  if (zeta < 1) {
    const wd = w0 * Math.sqrt(1 - zeta * zeta);
    progress = 1 - Math.exp(-zeta * w0 * time) * (Math.cos(wd * time) + ((zeta * w0) / wd) * Math.sin(wd * time));
  } else {
    progress = 1 - Math.exp(-w0 * time) * (1 + w0 * time);
  }
  // As in Remotion, clamping caps progress at 1 at each instant, so it can still dip on the return swing.
  if (overshootClamping) progress = Math.min(progress, 1);
  return from + (to - from) * progress;
}

function cubicBezier(x1: number, y1: number, x2: number, y2: number): EasingFunction {
  if (x1 < 0 || x1 > 1 || x2 < 0 || x2 > 1) throw new Error("Easing.bezier: x1 and x2 must be within [0, 1]");
  const curve = (s: number, p1: number, p2: number): number => ((1 - 3 * p2 + 3 * p1) * s + (3 * p2 - 6 * p1)) * s * s + 3 * p1 * s;
  const slope = (s: number, p1: number, p2: number): number => 3 * (1 - 3 * p2 + 3 * p1) * s * s + 2 * (3 * p2 - 6 * p1) * s + 3 * p1;
  return (x) => {
    if (x <= 0 || x >= 1) return x;
    // Solve curve(s) = x for s: Newton's method, falling back to bisection.
    let s = x;
    for (let i = 0; i < 8; i++) {
      const error = curve(s, x1, x2) - x;
      if (Math.abs(error) < 1e-7) return curve(s, y1, y2);
      const d = slope(s, x1, x2);
      if (Math.abs(d) < 1e-6) break;
      s -= error / d;
    }
    let lo = 0;
    let hi = 1;
    s = x;
    for (let i = 0; i < 40; i++) {
      if (curve(s, x1, x2) < x) lo = s;
      else hi = s;
      s = (lo + hi) / 2;
    }
    return curve(s, y1, y2);
  };
}

const easeIn = cubicBezier(0.42, 0, 1, 1);

/**
 * Easing functions for `interpolate`. The base curves (`quad`, `cubic`, …) ease in;
 * wrap them with `Easing.out(...)` or `Easing.inOut(...)` for the other directions.
 * @example
 * interpolate(t, [0, 1], [0, 100], { easing: Easing.inOut(Easing.cubic) })
 * interpolate(t, [0, 1], [0, 100], { easing: Easing.bezier(0.25, 0.1, 0.25, 1) })
 */
export const Easing = {
  linear: (t: number): number => t,
  /** CSS-like `ease-in`: `bezier(0.42, 0, 1, 1)`. */
  ease: (t: number): number => easeIn(t),
  quad: (t: number): number => t * t,
  cubic: (t: number): number => t * t * t,
  quart: (t: number): number => t ** 4,
  quint: (t: number): number => t ** 5,
  sine: (t: number): number => 1 - Math.cos((t * Math.PI) / 2),
  expo: (t: number): number => (t <= 0 ? 0 : 2 ** (10 * (t - 1))),
  circ: (t: number): number => 1 - Math.sqrt(1 - t * t),
  /** Pulls back before moving forward; larger `s` overshoots more. */
  back: (s = 1.70158): EasingFunction => (t) => t * t * ((s + 1) * t - s),
  /** A spring-like wobble; larger `bounciness` wobbles more. */
  elastic: (bounciness = 1): EasingFunction => (t) =>
    1 - Math.cos((t * Math.PI) / 2) ** 3 * Math.cos(t * bounciness * Math.PI),
  /** Bounces at the end, like a dropped ball. */
  bounce: (t: number): number => {
    const k = 7.5625;
    if (t < 1 / 2.75) return k * t * t;
    if (t < 2 / 2.75) return k * (t -= 1.5 / 2.75) * t + 0.75;
    if (t < 2.5 / 2.75) return k * (t -= 2.25 / 2.75) * t + 0.9375;
    return k * (t -= 2.625 / 2.75) * t + 0.984375;
  },
  /** A cubic Bézier curve, like CSS `cubic-bezier(x1, y1, x2, y2)`. */
  bezier: (x1: number, y1: number, x2: number, y2: number): EasingFunction => cubicBezier(x1, y1, x2, y2),
  /** Runs `easing` forwards (the identity; for readability). */
  in: (easing: EasingFunction): EasingFunction => easing,
  /** Runs `easing` backwards: fast start, slow end. */
  out: (easing: EasingFunction): EasingFunction => (t) => 1 - easing(1 - t),
  /** Eases in for the first half and out for the second. */
  inOut: (easing: EasingFunction): EasingFunction => (t) => (t < 0.5 ? easing(t * 2) / 2 : 1 - easing((1 - t) * 2) / 2),
};

/**
 * Start time for the `index`-th item of a staggered group: `start + index * each` (seconds).
 * @example items.map((item, i) => <Sequence from={stagger(i, 0.1, 0.5)}>…</Sequence>)
 */
export function stagger(index: number, each: number, start = 0): number {
  return start + index * each;
}

function hash(seed: number | string): number {
  const text = String(seed);
  let h = 2166136261;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 16777619);
  return h >>> 0;
}

/** @internal A seeded pseudo-random generator (mulberry32) returning numbers in [0, 1). */
export function prng(seed: number | string): () => number {
  let a = hash(seed);
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let r = Math.imul(a ^ (a >>> 15), 1 | a);
    r = (r + Math.imul(r ^ (r >>> 7), 61 | r)) ^ r;
    return ((r ^ (r >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * A deterministic pseudo-random number in [0, 1) for `seed`. Same seed, same number.
 * @example const x = random(`star-${i}`) * width
 */
export function random(seed: number | string): number {
  return prng(seed)();
}

// Memoized permutation tables (a pure cache: same seed, same table).
const permutations = new Map<string, Uint8Array>();

function permutation(seed: number | string): Uint8Array {
  const key = String(seed);
  let p = permutations.get(key);
  if (!p) {
    const next = prng(`noise:${key}`);
    const base = Array.from({ length: 256 }, (_, i) => i);
    for (let i = 255; i > 0; i--) {
      const j = Math.floor(next() * (i + 1));
      [base[i], base[j]] = [base[j]!, base[i]!];
    }
    p = Uint8Array.from([...base, ...base]);
    permutations.set(key, p);
  }
  return p;
}

const fade = (t: number): number => t * t * t * (t * (t * 6 - 15) + 10);
const lerp = (t: number, a: number, b: number): number => a + t * (b - a);

function grad(hash: number, x: number, y: number, z: number): number {
  const h = hash & 15;
  const u = h < 8 ? x : y;
  const v = h < 4 ? y : h === 12 || h === 14 ? x : z;
  return ((h & 1) === 0 ? u : -u) + ((h & 2) === 0 ? v : -v);
}

/**
 * Smooth seeded noise in about [-1, 1] (improved Perlin). Same inputs, same output.
 * @example const wobble = noise3D("card", i, t * 0.5, 0) * 20
 */
export function noise3D(seed: number | string, x: number, y: number, z: number): number {
  const p = permutation(seed);
  const X = Math.floor(x) & 255;
  const Y = Math.floor(y) & 255;
  const Z = Math.floor(z) & 255;
  x -= Math.floor(x);
  y -= Math.floor(y);
  z -= Math.floor(z);
  const u = fade(x);
  const v = fade(y);
  const w = fade(z);
  const A = p[X]! + Y;
  const AA = p[A]! + Z;
  const AB = p[A + 1]! + Z;
  const B = p[X + 1]! + Y;
  const BA = p[B]! + Z;
  const BB = p[B + 1]! + Z;
  return lerp(
    w,
    lerp(
      v,
      lerp(u, grad(p[AA]!, x, y, z), grad(p[BA]!, x - 1, y, z)),
      lerp(u, grad(p[AB]!, x, y - 1, z), grad(p[BB]!, x - 1, y - 1, z)),
    ),
    lerp(
      v,
      lerp(u, grad(p[AA + 1]!, x, y, z - 1), grad(p[BA + 1]!, x - 1, y, z - 1)),
      lerp(u, grad(p[AB + 1]!, x, y - 1, z - 1), grad(p[BB + 1]!, x - 1, y - 1, z - 1)),
    ),
  );
}

/**
 * Smooth seeded 2D noise in about [-1, 1]. Animate by feeding time into a coordinate.
 * @example const y = noise2D("float", i, t) * 30
 */
export function noise2D(seed: number | string, x: number, y: number): number {
  return noise3D(seed, x, y, 0);
}
