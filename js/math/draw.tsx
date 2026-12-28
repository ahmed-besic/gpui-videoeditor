/** Draws the glyphs of `tex` inside an `<svg>`: written stroke by stroke, or turning into others. */

import { interpolateColors, useTime } from "gve";
import type { GveElement } from "gve";
import { arc, between, contourPath, glyphPath, match } from "./tex.ts";
import type { Glyph, Quad } from "./tex.ts";

type Look = {
  /** Default `#fff`. */
  color?: string;
  /** Colors of parts, by name: `{ x: "#58c4dd" }`. */
  colors?: Record<string, string>;
  opacity?: number;
};

/** Props of `<Write>`. */
export type WriteProps = Look & {
  glyphs: Glyph[];
  /** Seconds before the first glyph starts. Default 0. */
  delay?: number;
  /** Seconds until the last one is filled in. Default 1.5. */
  duration?: number;
};

/** Props of `<Morph>`. */
export type MorphProps = Look & {
  from: Glyph[];
  to: Glyph[];
  /** Names of parts that become parts of another name: `[["y", "f"]]`. Those of the same name pair up anyway. */
  pairs?: readonly (readonly [string, string])[];
  /** Seconds `from` holds still before it changes. Default 0. */
  delay?: number;
  /** Seconds the change takes. Default 1.5. */
  duration?: number;
};

const clamp01 = (x: number): number => Math.min(1, Math.max(0, x));
/** Slow at both ends, fast in the middle. */
const smooth = (x: number): number => {
  const p = clamp01(x);
  return p * p * p * (10 + p * (6 * p - 15));
};

/** How far through `duration` it is, from `delay` on. */
function progress({ delay = 0, duration = 1.5 }: { delay?: number; duration?: number }): number {
  const t = useTime() - delay;
  return duration > 0 ? clamp01(t / duration) : t < 0 ? 0 : 1;
}

/**
 * Writes an equation by hand: each glyph's outline draws itself, then fills in, one after another.
 * Goes inside an `<svg>`, and stays once written.
 * @example
 * <svg viewBox="0 0 1920 1080" class="size-full">
 *   <Write glyphs={tex("a^2 + b^2 = c^2", { x: 960, y: 560 })} delay={0.5} colors={{ c: "#fc6255" }} />
 * </svg>
 */
export function Write({ glyphs, delay, duration, ...look }: WriteProps): GveElement {
  return <g>{written(glyphs, progress({ delay, duration }), look)}</g>;
}

/**
 * Turns one equation into another: symbols both have travel to their new places, the rest of
 * `from` fades out and the rest of `to` is written. Shows `from` until `delay`, and `to` after.
 * @example
 * const at = { x: 960, y: 560 }
 * <Morph from={tex("a^2 - b^2", at)} to={tex("(a+b)(a-b)", at)} delay={2} />
 */
export function Morph({ from, to, pairs, delay, duration, ...look }: MorphProps): GveElement {
  const p = progress({ delay, duration });
  if (p === 0 || p === 1) return <g>{written(p === 0 ? from : to, 1, look)}</g>;
  const { moving, leaving, arriving } = match(from, to, pairs);
  const e = smooth(p), { opacity = 1 } = look;
  return (
    <g>
      {leaving.map((g) => filled(glyphPath(g), color(g, look), opacity * (1 - smooth(p / 0.4))))}
      {moving.map(([a, b]) => {
        const d = between(a, b, e);
        if (d !== undefined) {
          const [start, end] = [color(a, look), color(b, look)];
          const fill = start === end ? end : interpolateColors(e, [0, 1], [start, end]);
          return <path d={d} transform="scale(0.01)" fill={fill} fillOpacity={opacity} />;
        }
        // Different shapes: one fades into the other on the way.
        const x = a.x + (b.x - a.x) * e, y = a.y + (b.y - a.y) * e - arc(a, b, e);
        return [a, b].map((g) => (
          <g transform={`translate(${(x - g.x).toFixed(2)} ${(y - g.y).toFixed(2)})`}>
            {filled(glyphPath(g), color(g, look), opacity * (g === a ? 1 - e : e))}
          </g>
        ));
      })}
      {written(arriving, (p - 0.45) / 0.55, look)}
    </g>
  );
}

const color = (g: Glyph, look: Look): string => look.colors?.[g.part] ?? look.color ?? "#fff";

const filled = (d: string, fill: string, opacity: number): GveElement | null =>
  opacity <= 0 ? null : <path d={d} fill={fill} fillOpacity={opacity} />;

/** `glyphs`, `p` of the way through being written. */
function written(glyphs: Glyph[], p: number, look: Look): (GveElement | null)[] {
  const { opacity = 1 } = look;
  // How much of the time passes before the last glyph starts.
  const last = Math.max(1, glyphs.length - 1), lag = Math.min(0.75, 0.09 * last);
  return glyphs.flatMap((g, i) => {
    const own = clamp01((p - (lag * i) / last) / (1 - lag));
    if (own === 0) return [];
    const ink = color(g, look), drawn = smooth(own / 0.65), fill = smooth((own - 0.45) / 0.55);
    if (fill === 1) return [filled(glyphPath(g), ink, opacity)];
    return [
      filled(glyphPath(g), ink, opacity * fill),
      ...g.contours.map((contour) => {
        const length = contourLength(contour);
        return (
          <path
            d={contourPath(contour)}
            fill="none"
            stroke={ink}
            strokeWidth="2"
            strokeOpacity={opacity * (1 - fill)}
            strokeDasharray={`${(length * drawn).toFixed(2)} ${(length * 1.2).toFixed(2)}`}
          />
        );
      }),
    ];
  });
}

/** About how long a contour is: between each curve's chord and its two arms. */
const contourLength = (contour: Quad[]): number =>
  contour.reduce(
    (sum, [x, y, cx, cy, ex, ey]) => sum + (Math.hypot(ex - x, ey - y) + Math.hypot(cx - x, cy - y) + Math.hypot(ex - cx, ey - cy)) / 2,
    0,
  );
