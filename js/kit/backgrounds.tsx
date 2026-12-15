/** `<Background>`: full-frame animated backdrops. */

import { useTime, useVideo } from "gve";
import type { Child, GveElement } from "gve";
import { cx } from "./shared.ts";

/** Props of `<Background>`. */
export type BackgroundProps = {
  /**
   * - `gradient`: a two-color gradient whose angle drifts slowly.
   * - `grid`: the gradient under thin grid lines that pan diagonally.
   * - `dots`: the gradient under a drifting dot grid that slowly breathes.
   *
   * Default `"gradient"`.
   */
  preset?: "gradient" | "grid" | "dots";
  /** Gradient colors as hex (`#rrggbb`). Default deep navy to indigo. */
  colors?: readonly [string, string];
  /** Color of grid lines and dots, any CSS color. Default faint white. */
  accent?: string;
  /** Grid cell size in px. Default 80 (grid) or 48 (dots). */
  cell?: number;
  /** Motion speed multiplier; 0 holds still. Default 1. */
  speed?: number;
  /** Extra classes for the layer. */
  class?: string;
};

/**
 * A full-frame backdrop (`absolute inset-0`). Put it first, so the content paints over it.
 * Cheap at any size: patterns are one cached SVG that only moves (thousands of nodes per frame
 * are slow; draw repeating marks as one SVG `<pattern>`).
 * @example
 * <div class="size-full">
 *   <Background preset="grid" colors={["#020617", "#172554"]} />
 *   <TitleCard title="Hello" />
 * </div>
 */
export function Background({ preset = "gradient", colors = ["#020617", "#1e1b4b"], accent, cell, speed = 1, class: cls }: BackgroundProps): GveElement {
  const t = useTime() * speed;
  const { width, height } = useVideo();
  const angle = 160 + 12 * Math.sin(t * 0.25);
  const gradient = `bg-linear-[${angle.toFixed(2)}deg] from-[${colors[0]}] to-[${colors[1]}]`;
  if (preset === "gradient") return <div class={cx("absolute inset-0", gradient, cls)} />;
  if (preset === "grid") {
    const size = cell ?? 80;
    return (
      <div class={cx("absolute inset-0 overflow-hidden", gradient, cls)}>
        <Tiles size={size} width={width} height={height} shift={t * 12}>
          <path d={`M${size} 0H0V${size}`} fill="none" stroke={accent ?? "rgba(255,255,255,0.08)"} strokeWidth={2} />
        </Tiles>
      </div>
    );
  }
  const size = cell ?? 48;
  return (
    <div class={cx("absolute inset-0 overflow-hidden", gradient, cls)}>
      <Tiles size={size} width={width} height={height} shift={t * 8} opacity={0.75 + 0.25 * Math.sin(t * 1.3)}>
        <circle cx={size / 2} cy={size / 2} r={2.5} fill={accent ?? "rgba(255,255,255,0.35)"} />
      </Tiles>
    </div>
  );
}

/**
 * One SVG filled with a repeating tile, one cell larger than the frame each way. Its markup never
 * changes, so it's rasterized once and cached; motion is only a translate (wrapped to one cell)
 * and an opacity, which cost nothing per frame.
 */
function Tiles({ size, width, height, shift, opacity = 1, children }: { size: number; width: number; height: number; shift: number; opacity?: number; children: Child }): GveElement {
  const [w, h] = [width + 2 * size, height + 2 * size];
  const offset = (shift % size) - size;
  return (
    <svg viewBox={`0 0 ${w} ${h}`} class="absolute left-0 top-0" style={{ width: w, height: h, x: offset, y: offset, opacity }}>
      <defs>
        <pattern id="tile" width={size} height={size} patternUnits="userSpaceOnUse">
          {children}
        </pattern>
      </defs>
      <rect width={w} height={h} fill="url(#tile)" />
    </svg>
  );
}
