/** Small helpers shared by the kit components. */

import { Easing, interpolate } from "gve";
import type { EasingFunction } from "gve";

/** Joins class names, skipping empty ones. */
export const cx = (...classes: (string | false | undefined)[]): string => classes.filter(Boolean).join(" ");

/** 0 → 1 over `duration` seconds from `start`, eased (default ease-out cubic), clamped at both ends. */
export const ramp = (t: number, start: number, duration: number, easing: EasingFunction = Easing.out(Easing.cubic)): number =>
  interpolate(t, [start, start + duration], [0, 1], { easing, extrapolateLeft: "clamp", extrapolateRight: "clamp" });

/** A fraction as a CSS percentage. */
export const pct = (fraction: number): string => `${fraction * 100}%`;

/** Non-breaking space: GVE collapses runs of normal spaces, as browsers do. */
export const NBSP = " ";
