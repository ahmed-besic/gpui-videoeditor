/**
 * The `gve` library. A video is a pure function of time: the default export of
 * `scene.tsx` is rendered once per frame, in any order, possibly in parallel
 * processes. All times are in seconds.
 *
 * Keep scenes pure: derive everything from time. Don't keep mutable state at
 * module level (counters, caches that change output); it breaks seeking and
 * parallel rendering. `Math.random()` is seeded per frame and `Date` is frozen.
 *
 * @example
 * import { useTime, Sequence, interpolate } from "gve"
 * export const meta = { width: 1920, height: 1080, fps: 30, duration: 10 }
 * export default function Video() {
 *   const t = useTime()
 *   return <div class="size-full bg-black" style={{ opacity: interpolate(t, [0, 1], [0, 1]) }} />
 * }
 */

export { createElement, Fragment, useEffect, useFrame, useRef, useState, useTime, useVideo } from "./jsx-runtime.ts";
export type { Child, CommonProps, Component, GveElement, Style, VideoInfo } from "./jsx-runtime.ts";
export { AbsoluteFill, Loop, Sequence, Series } from "./time.ts";
export type { LoopProps, SequenceProps, SeriesSequenceProps } from "./time.ts";
export { Easing, interpolate, interpolateColors, noise2D, noise3D, random, spring, stagger } from "./animation.ts";
export type { EasingFunction, Extrapolate, InterpolateOptions, SpringConfig, SpringOptions } from "./animation.ts";
export { cube, fade, flip, linearTiming, slide, springTiming, Transition, TransitionSeries, wipe, zoom } from "./transitions.ts";
export type {
  SlideDirection,
  TransitionLayer,
  TransitionPhase,
  TransitionPresentation,
  TransitionProps,
  TransitionSeriesSequenceProps,
  TransitionSeriesTransitionProps,
  TransitionTiming,
} from "./transitions.ts";
export { Captions, cuesToWords, paginate, parseSRT, parseVTT } from "./captions.ts";
export type { CaptionLook, CaptionsProps, Cue, Page, PaginateOptions, Word } from "./captions.ts";
export { parseCSV, splitChars, splitWords, typewriter } from "./text.ts";
export type { PieceProps } from "./text.ts";
