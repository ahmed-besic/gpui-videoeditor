/** Time structure: sequences, series, loops. All times are in seconds. */

import { currentScope, GveElement, jsx, shift } from "./jsx-runtime.ts";
import type { Child, CommonProps } from "./jsx-runtime.ts";

/** Props of `<Sequence>`. Times are in seconds. */
export type SequenceProps = Omit<CommonProps, "children"> & {
  /** Start, in seconds, relative to the enclosing sequence. Default 0. */
  from?: number;
  /** Length in seconds. Default: until the end of the video. */
  duration?: number;
  /** Label shown on the timeline. */
  name?: string;
  /** Content, or a function of local time in seconds. */
  children?: Child | ((t: number) => Child);
};

/**
 * Shows its children from `from` for `duration` seconds, with time shifted so that
 * `useTime()` inside starts at 0. Lays out as `absolute inset-0` unless `class` says otherwise.
 * It stays in the tree while inactive (without children), so the timeline can show it.
 * @example
 * <Sequence from={2} duration={3} name="Title">
 *   <Title />
 * </Sequence>
 * <Sequence from={5}>{(t) => <div style={{ opacity: t }} />}</Sequence>
 */
export function Sequence({ from = 0, duration, name = "Sequence", children, ...rest }: SequenceProps): GveElement {
  const parent = currentScope("<Sequence>");
  const absoluteFrom = parent.start + from;
  const end = Math.min(parent.end, duration === undefined ? parent.end : absoluteFrom + duration);
  // The marker shows the window clipped to the parent's.
  const markerFrom = Math.max(absoluteFrom, parent.start);
  // Same frame tolerance as `useFrame`, so float noise (0.1 + 0.2) never makes an edge a frame late.
  const epsilon = 1e-6 / parent.video.fps;
  // Whether it shows follows the output frame, so a motion-blurred cut stays hard.
  const frameLocal = parent.frameT - from;
  const active = frameLocal >= -epsilon && absoluteFrom + frameLocal < end - epsilon;
  const scope = {
    ...parent,
    t: Math.max(0, parent.t - from),
    frameT: Math.max(0, frameLocal),
    start: absoluteFrom,
    end,
    path: `${parent.path}/${name}@${absoluteFrom}`,
  };
  return jsx("sequence", {
    ...rest,
    name,
    from: markerFrom,
    duration: Math.max(0, end - markerFrom),
    children: active ? shift(scope, children) : undefined,
  });
}

/** Props of `<Series.Sequence>`. Times are in seconds. */
export type SeriesSequenceProps = Omit<SequenceProps, "from" | "duration"> & {
  /** Length in seconds. */
  duration: number;
  /** Shifts this and every later sequence, in seconds. Negative overlaps the previous one. Default 0. */
  offset?: number;
};

function SeriesSequence(_props: SeriesSequenceProps): never {
  throw new Error("<Series.Sequence> must be a direct child of <Series>");
}

function flatten(children: unknown): unknown[] {
  if (Array.isArray(children)) return children.flatMap(flatten);
  return children == null || typeof children === "boolean" ? [] : [children];
}

function SeriesImpl({ children }: { children?: Child }): GveElement[] {
  let at = 0;
  return flatten(children).map((child) => {
    if (!(child instanceof GveElement) || child.type !== SeriesSequence) {
      throw new Error("<Series> children must be <Series.Sequence> elements");
    }
    const { duration, offset = 0, ...rest } = child.props;
    if (typeof duration !== "number" || typeof offset !== "number") {
      throw new Error("<Series.Sequence> needs a numeric `duration` (and `offset`, if given), in seconds");
    }
    at += offset;
    const sequence = jsx(Sequence, { ...rest, from: at, duration }, child.key);
    sequence.source = child.source;
    at += duration;
    return sequence;
  });
}

/**
 * Plays `<Series.Sequence>` children back to back. Each one's `duration` is in seconds;
 * `offset` shifts it (and everything after it) later, or earlier when negative.
 * @example
 * <Series>
 *   <Series.Sequence duration={2}><Intro /></Series.Sequence>
 *   <Series.Sequence duration={3} offset={-0.5}><Main /></Series.Sequence>
 * </Series>
 */
export const Series: ((props: { children?: Child }) => GveElement[]) & {
  /** One step of a `<Series>`; see `Series`. */
  Sequence: (props: SeriesSequenceProps) => never;
} = Object.assign(SeriesImpl, { Sequence: SeriesSequence });

/** Props of `<Loop>`. Times are in seconds. */
export type LoopProps = Omit<SequenceProps, "from" | "duration"> & {
  /** Length of one iteration, in seconds. */
  duration: number;
  /** Number of iterations. Default: forever. */
  times?: number;
};

/**
 * Repeats its children every `duration` seconds, `times` times (default: forever; `2.5` plays
 * half of the third iteration; `0` renders nothing).
 * `useTime()` inside restarts at 0 on each iteration.
 * @example <Loop duration={1.5}><Pulse /></Loop>
 */
export function Loop({ duration, times = Infinity, name = "Loop", ...rest }: LoopProps): GveElement | null {
  if (!(times > 0)) return null;
  const { frameT, video } = currentScope("<Loop>");
  const iteration = Math.max(0, Math.min(Math.ceil(times) - 1, Math.floor(frameT / duration + 1e-6 / video.fps / duration)));
  const from = iteration * duration;
  // A fractional `times` plays that fraction of the last iteration.
  return jsx(Sequence, { ...rest, name, from, duration: Math.min(duration, times * duration - from) });
}

/**
 * A full-size layer: `absolute inset-0 flex flex-col`, plus your classes.
 * @example <AbsoluteFill class="items-center justify-center bg-black">…</AbsoluteFill>
 */
export function AbsoluteFill({ class: cls, className, ...rest }: CommonProps): GveElement {
  const extra = [cls, className].filter(Boolean).join(" ");
  return jsx("div", { ...rest, class: extra ? `absolute inset-0 flex flex-col ${extra}` : "absolute inset-0 flex flex-col" });
}
