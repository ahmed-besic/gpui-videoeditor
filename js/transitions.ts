/**
 * Transitions, Remotion-style: `<TransitionSeries>` overlaps neighbouring scenes while a
 * presentation (fade, slide, wipe, zoom, flip, cube) moves between them, and `<Transition>`
 * brings a single element in and out. Presentations are plain style values on wrapper divs.
 * All times are in seconds.
 */

import { Easing, spring } from "./animation.ts";
import type { EasingFunction, SpringConfig } from "./animation.ts";
import { currentScope, GveElement, jsx } from "./jsx-runtime.ts";
import type { Child, CommonProps, Style } from "./jsx-runtime.ts";
import { Sequence } from "./time.ts";
import type { SequenceProps } from "./time.ts";

/**
 * How a transition's progress runs from 0 to 1. Times are in seconds; `fps` is the video's frame
 * rate (a spring's natural length is measured in whole frames, as in Remotion).
 */
export type TransitionTiming = {
  /** Length of the transition, in seconds. */
  getDuration: (fps: number) => number;
  /** Progress `t` seconds into the transition: 0 at the start, 1 at the end (springs may overshoot on the way). */
  getProgress: (t: number, fps: number) => number;
};

/**
 * Progress that runs linearly (or along `easing`) over `duration` seconds.
 * @example <TransitionSeries.Transition presentation={fade()} timing={linearTiming({ duration: 0.5, easing: Easing.inOut(Easing.cubic) })} />
 */
export function linearTiming({ duration, easing = Easing.linear }: { duration: number; easing?: EasingFunction }): TransitionTiming {
  if (!(duration > 0)) throw new Error(`linearTiming: duration must be a positive number of seconds, got ${duration}`);
  return { getDuration: () => duration, getProgress: (t) => easing(Math.min(1, Math.max(0, t / duration))) };
}

const REST_THRESHOLD = 0.005;

/**
 * Remotion's `measureSpring`, in seconds: step whole frames until a 0 → 1 spring is within the
 * threshold, then keep going until it has stayed there for 20 frames. Clamping is ignored, as there.
 */
function measureSpring(config: SpringConfig, fps: number): number {
  const off = (frame: number): number => Math.abs(1 - spring({ t: frame / fps, config: { ...config, overshootClamping: false } }));
  let frame = 0;
  while (off(frame) >= REST_THRESHOLD) frame++;
  let finished = frame;
  for (let i = 0; i < 20; i++) {
    frame++;
    if (off(frame) >= REST_THRESHOLD) {
      i = 0;
      finished = frame + 1;
    }
  }
  return finished / fps;
}

/**
 * Progress that follows a spring. Without `duration`, the transition lasts until the spring
 * settles (Remotion's `measureSpring`, so the default config takes 28 frames); with it, the
 * spring is stretched or squeezed to fit.
 * @example <TransitionSeries.Transition presentation={slide()} timing={springTiming({ config: { damping: 200 }, duration: 0.6 })} />
 */
export function springTiming({ config = {}, duration }: { config?: SpringConfig; duration?: number } = {}): TransitionTiming {
  if (!((config.damping ?? 10) > 0)) throw new Error("springTiming: a spring without damping never settles; set config.damping > 0");
  if (duration !== undefined && !(duration > 0)) throw new Error(`springTiming: duration must be a positive number of seconds, got ${duration}`);
  const getDuration = (fps: number): number => duration ?? measureSpring(config, fps);
  return {
    getDuration,
    getProgress: (t, fps) => {
      // Ends exactly at 1, so nothing jumps when the transition's wrapper goes away.
      if (t >= getDuration(fps)) return 1;
      return spring({ t: duration === undefined ? t : (t * measureSpring(config, fps)) / duration, config });
    },
  };
}

/** Which side of a transition a scene is on. */
export type TransitionPhase = "entering" | "exiting";

/**
 * How a presentation draws one scene: `style` for the scene's layer and, for reveals, a
 * `clip` style for a clipping (overflow-hidden) box around it. Percent `x`/`y` are of the box.
 * 3D presentations set `perspective`: how far, in px, the viewer is from a box around the layer.
 */
export type TransitionLayer = { style?: Style; clip?: Style; perspective?: number };

/**
 * Draws a scene at `progress` (0 → 1) of a transition. Write your own as a plain function.
 * @example const rise: TransitionPresentation = (p, phase) => (phase === "entering" ? { style: { opacity: p, y: (1 - p) * 40 } } : {})
 */
export type TransitionPresentation = (progress: number, phase: TransitionPhase) => TransitionLayer;

/** Where the entering scene comes from. */
export type SlideDirection = "from-left" | "from-right" | "from-top" | "from-bottom";

const pct = (fraction: number): string => `${fraction * 100}%`;

// The axis a direction moves along, and the side (-1 = left/top) the entering scene starts on.
const DIRECTIONS = {
  "from-left": ["x", -1],
  "from-right": ["x", 1],
  "from-top": ["y", -1],
  "from-bottom": ["y", 1],
} as const satisfies Record<SlideDirection, readonly ["x" | "y", number]>;

/**
 * The entering scene fades in over the exiting one, as in Remotion. That's a crossfade only when
 * scenes paint their own opaque background. For scenes over a shared background, pass
 * `shouldFadeOutExitingScene: true` so the exiting scene fades out as the entering one fades in
 * (otherwise both show at once, then the exiting one cuts away).
 * @example
 * <TransitionSeries.Transition presentation={fade()} timing={linearTiming({ duration: 0.5 })} />
 * <TransitionSeries.Transition presentation={fade({ shouldFadeOutExitingScene: true })} timing={linearTiming({ duration: 0.5 })} />
 */
export function fade({ shouldFadeOutExitingScene = false }: { shouldFadeOutExitingScene?: boolean } = {}): TransitionPresentation {
  return (p, phase) => {
    if (phase === "entering") return { style: { opacity: p } };
    return shouldFadeOutExitingScene ? { style: { opacity: 1 - p } } : {};
  };
}

/**
 * The entering scene slides in from `direction` and pushes the exiting one out, as in Remotion.
 * With `mode: "cover"`, the exiting scene stays put and the entering one slides over it.
 * @example
 * <TransitionSeries.Transition presentation={slide({ direction: "from-right" })} timing={linearTiming({ duration: 0.5 })} />
 * <TransitionSeries.Transition presentation={slide({ direction: "from-bottom", mode: "cover" })} timing={springTiming({ config: { damping: 200 } })} />
 */
export function slide({ direction = "from-left", mode = "push" }: { direction?: SlideDirection; mode?: "push" | "cover" } = {}): TransitionPresentation {
  const [axis, side] = DIRECTIONS[direction];
  return (p, phase) => {
    if (phase === "entering") return { style: { [axis]: pct(side * (1 - p)) } };
    return mode === "push" ? { style: { [axis]: pct(-side * p) } } : {};
  };
}

/**
 * The entering scene is revealed by a straight edge sweeping across from `direction`
 * (a rectangular clip; diagonal wipes aren't supported).
 * @example <TransitionSeries.Transition presentation={wipe({ direction: "from-left" })} timing={linearTiming({ duration: 0.6 })} />
 */
export function wipe({ direction = "from-left" }: { direction?: SlideDirection } = {}): TransitionPresentation {
  const [axis, side] = DIRECTIONS[direction];
  // The clip box slides in from `direction` while the scene inside slides the other way, so it stays put.
  return (p, phase) =>
    phase === "entering" ? { clip: { [axis]: pct(side * (1 - p)) }, style: { [axis]: pct(-side * (1 - p)) } } : {};
}

/**
 * Moves forward through the cut: the exiting scene grows from 1 to `to`, and the entering one
 * grows from `from` to 1 while fading in. Needs scale support in the renderer.
 * @example <TransitionSeries.Transition presentation={zoom({ from: 0.6 })} timing={linearTiming({ duration: 0.5 })} />
 */
export function zoom({ from = 0.8, to = 1.2 }: { from?: number; to?: number } = {}): TransitionPresentation {
  return (p, phase): TransitionLayer =>
    phase === "entering" ? { style: { scale: from + (1 - from) * p, opacity: p } } : { style: { scale: 1 + (to - 1) * p } };
}

// The rotation key for a direction's axis, and the sign that turns the entering scene in from
// that side (rotateX tips the top away for positive angles, so y flips the sign).
function turn(direction: SlideDirection): ["rotateY" | "rotateX", number] {
  const [axis, side] = DIRECTIONS[direction];
  return axis === "x" ? ["rotateY", side] : ["rotateX", -side];
}

/**
 * Turns the scene over like a card, in perspective, as in Remotion: the exiting scene is the
 * front, the entering one the back. `from-left`/`from-right` flip around the vertical axis,
 * `from-top`/`from-bottom` around the horizontal one. `perspective` is the viewer's distance in px.
 * @example <TransitionSeries.Transition presentation={flip()} timing={linearTiming({ duration: 0.6 })} />
 */
export function flip({ direction = "from-left", perspective = 1000 }: { direction?: SlideDirection; perspective?: number } = {}): TransitionPresentation {
  const [key, sign] = turn(direction);
  return (p, phase) => ({
    perspective,
    // Each face hides while it's turned away, so the card shows one at a time.
    style: { [key]: phase === "entering" ? sign * 180 * (1 - p) : -sign * 180 * p, backfaceVisibility: "hidden" },
  });
}

/**
 * Turns the scenes like the sides of a cube, in perspective: the entering scene comes round from
 * `direction` as the exiting one turns away, hinged at their shared edge. `perspective` is the
 * viewer's distance in px.
 * @example <TransitionSeries.Transition presentation={cube({ direction: "from-right" })} timing={linearTiming({ duration: 0.8, easing: Easing.inOut(Easing.cubic) })} />
 */
export function cube({ direction = "from-right", perspective = 1000 }: { direction?: SlideDirection; perspective?: number } = {}): TransitionPresentation {
  const [axis, side] = DIRECTIONS[direction];
  const [key, sign] = turn(direction);
  const origin = axis === "x" ? "originX" : "originY";
  // The shared edge slides across with the scenes, so the two faces stay a right angle apart.
  // Seen from beside the cube (the viewer is at its center), a face nearly edge-on shows its
  // back, which a cube's other face would cover: hide it.
  return (p, phase) =>
    phase === "entering"
      ? { perspective, style: { [axis]: pct(side * (1 - p)), [origin]: side > 0 ? 0 : 1, [key]: sign * 90 * (1 - p), backfaceVisibility: "hidden" } }
      : { perspective, style: { [axis]: pct(-side * p), [origin]: side > 0 ? 1 : 0, [key]: -sign * 90 * p, backfaceVisibility: "hidden" } };
}

/** Props of `<TransitionSeries.Sequence>`. Times are in seconds. */
export type TransitionSeriesSequenceProps = Omit<SequenceProps, "from" | "duration"> & {
  /** Length in seconds, including the parts that overlap neighbouring transitions. */
  duration: number;
};

/** Props of `<TransitionSeries.Transition>`. */
export type TransitionSeriesTransitionProps = {
  /** How the scenes change over. Default `fade()`. */
  presentation?: TransitionPresentation;
  /** How long it takes and how progress runs, e.g. `linearTiming({ duration: 0.5 })`. */
  timing: TransitionTiming;
};

function TransitionSeriesSequence(_props: TransitionSeriesSequenceProps): never {
  throw new Error("<TransitionSeries.Sequence> must be a direct child of <TransitionSeries>");
}

function TransitionSeriesTransition(_props: TransitionSeriesTransitionProps): never {
  throw new Error("<TransitionSeries.Transition> must be a direct child of <TransitionSeries>");
}

function flatten(children: unknown): unknown[] {
  if (Array.isArray(children)) return children.flatMap(flatten);
  return children == null || typeof children === "boolean" ? [] : [children];
}

const isPresentation = (value: unknown): value is TransitionPresentation => typeof value === "function";

const isTiming = (value: unknown): value is TransitionTiming =>
  typeof value === "object" &&
  value !== null &&
  "getDuration" in value &&
  typeof value.getDuration === "function" &&
  "getProgress" in value &&
  typeof value.getProgress === "function";

/** A transition, with its duration resolved at the video's frame rate. */
type Change = { presentation: TransitionPresentation; timing: TransitionTiming; duration: number };

const joinClass = (...classes: unknown[]): string | undefined =>
  classes.filter((c) => typeof c === "string" && c !== "").join(" ") || undefined;

/** Wraps a full-size scene in the layer a presentation asked for. */
function present({ style, clip, perspective }: TransitionLayer, scene: GveElement): GveElement {
  let layer = jsx("div", { class: "absolute inset-0", style, children: scene });
  if (perspective !== undefined) layer = jsx("div", { class: "absolute inset-0", style: { perspective }, children: layer });
  return clip ? jsx("div", { class: "absolute inset-0 overflow-hidden", style: clip, children: layer }) : layer;
}

function TransitionSeriesImpl({ children }: { children?: Child }): GveElement[] {
  const { frameT: now, video } = currentScope("<TransitionSeries>");
  const { fps } = video;
  // Same frame tolerance as <Sequence>, so float noise never adds a stray transition frame.
  const epsilon = 1e-6 / fps;
  const steps = flatten(children).map((child): { change: Change } | { sequence: GveElement } => {
    if (child instanceof GveElement && child.type === TransitionSeriesSequence) return { sequence: child };
    if (child instanceof GveElement && child.type === TransitionSeriesTransition) {
      const { presentation = fade(), timing } = child.props;
      if (!isPresentation(presentation) || !isTiming(timing)) {
        throw new Error("<TransitionSeries.Transition> needs `timing` (e.g. linearTiming({ duration: 0.5 })) and an optional `presentation` (e.g. fade())");
      }
      return { change: { presentation, timing, duration: timing.getDuration(fps) } };
    }
    throw new Error("<TransitionSeries> children must be <TransitionSeries.Sequence> or <TransitionSeries.Transition> elements");
  });
  const changeAt = (i: number): Change | undefined => {
    const step = steps[i];
    return step && "change" in step ? step.change : undefined;
  };
  const isSequence = (i: number): boolean => {
    const step = steps[i];
    return step !== undefined && "sequence" in step;
  };
  let at = 0;
  return steps.flatMap((step, i) => {
    if ("change" in step) {
      if (!isSequence(i - 1) || !isSequence(i + 1)) {
        throw new Error("<TransitionSeries.Transition> must sit between two <TransitionSeries.Sequence> elements");
      }
      return [];
    }
    const { duration, class: cls, className, style, id, children: content, ...rest } = step.sequence.props;
    if (typeof duration !== "number") throw new Error("<TransitionSeries.Sequence> needs a numeric `duration`, in seconds");
    const enter = changeAt(i - 1);
    const exit = changeAt(i + 1);
    const [enterDuration, exitDuration] = [enter?.duration ?? 0, exit?.duration ?? 0];
    // Otherwise the scenes before and after it would overlap too: three on screen at once.
    if (enterDuration + exitDuration > duration + epsilon) {
      throw new Error(
        `<TransitionSeries.Sequence${typeof rest.name === "string" ? ` name="${rest.name}"` : ""}> lasts ${duration}s, shorter than its transitions (${enterDuration}s in + ${exitDuration}s out); lengthen it or shorten them`,
      );
    }
    const from = at;
    const exitAt = duration - exitDuration;
    at += exitAt;
    const render = (t: number): GveElement => {
      let scene = jsx("div", {
        class: joinClass("absolute inset-0", cls, className),
        style,
        id,
        children: typeof content === "function" ? content(t) : content,
      });
      // Phases follow the output frame, like which scenes show (see `<Sequence>`).
      const { frameT } = currentScope("<TransitionSeries>");
      if (exit && frameT >= exitAt - epsilon) scene = present(exit.presentation(exit.timing.getProgress(Math.max(0, t - exitAt), fps), "exiting"), scene);
      if (enter && frameT < enterDuration - epsilon) scene = present(enter.presentation(enter.timing.getProgress(t, fps), "entering"), scene);
      return scene;
    };
    // Tells `gve check` that this scene and the next are meant to be over each other.
    const exiting = (exit && now - from >= exitAt - epsilon) || undefined;
    const sequence = jsx(Sequence, { ...rest, from, duration, exiting, children: render }, step.sequence.key);
    sequence.source = step.sequence.source;
    return [sequence];
  });
}

/**
 * Plays `<TransitionSeries.Sequence>` children back to back, with a
 * `<TransitionSeries.Transition>` between any two. During a transition both scenes render
 * (the next one on top), so each transition shortens the total by its duration. Inside each
 * sequence, `useTime()` starts at 0 when the sequence appears, at the start of its incoming
 * transition. A sequence's `class` lays out its full-size content box.
 * @example
 * <TransitionSeries>
 *   <TransitionSeries.Sequence duration={3}><Intro /></TransitionSeries.Sequence>
 *   <TransitionSeries.Transition presentation={slide({ direction: "from-right" })} timing={linearTiming({ duration: 0.5 })} />
 *   <TransitionSeries.Sequence duration={4} class="flex items-center justify-center"><Main /></TransitionSeries.Sequence>
 * </TransitionSeries>
 * // Intro plays 0–3s, Main 2.5–6.5s; they overlap during the slide.
 */
export const TransitionSeries: ((props: { children?: Child }) => GveElement[]) & {
  /** One scene of a `<TransitionSeries>`; see `TransitionSeries`. */
  Sequence: (props: TransitionSeriesSequenceProps) => never;
  /** A transition between the two sequences around it; see `TransitionSeries`. */
  Transition: (props: TransitionSeriesTransitionProps) => never;
} = Object.assign(TransitionSeriesImpl, { Sequence: TransitionSeriesSequence, Transition: TransitionSeriesTransition });

/** Props of `<Transition>`. */
export type TransitionProps = CommonProps & {
  /** Plays as the enclosing sequence starts. */
  in?: TransitionPresentation;
  /** Plays backwards as the enclosing sequence ends (`out={slide()}` slides back out to the left). */
  out?: TransitionPresentation;
  /** Timing of both. Default `linearTiming({ duration: 0.5 })`. */
  timing?: TransitionTiming;
};

/**
 * A div whose content transitions in when its sequence starts and out when it ends. With a
 * clipping or 3D presentation (`wipe`, `flip`, `cube`), the content sits in an inner box, so keep flex
 * layout on a child.
 * @example
 * <Sequence from={1} duration={3}>
 *   <Transition in={slide({ direction: "from-bottom" })} out={fade()} class="text-6xl font-bold">Hello</Transition>
 * </Sequence>
 */
export function Transition({
  in: enter,
  out: exit,
  timing = linearTiming({ duration: 0.5 }),
  class: cls,
  className,
  style,
  children,
  ...rest
}: TransitionProps): GveElement {
  const { t, start, end, video } = currentScope("<Transition>");
  const { fps } = video;
  const epsilon = 1e-6 / fps;
  const duration = timing.getDuration(fps);
  const exitAt = end - start - duration;
  const layer =
    exit && t >= exitAt - epsilon
      ? exit(timing.getProgress(Math.max(0, exitAt + duration - t), fps), "entering")
      : enter && t < duration - epsilon
        ? enter(timing.getProgress(t, fps), "entering")
        : {};
  // The same answers on every frame, so the layout never changes mid-sequence.
  const probes = [enter, exit].map((presentation) => presentation?.(0.5, "entering"));
  const clips = probes.some((probe) => probe?.clip);
  const wraps = clips || probes.some((probe) => probe?.perspective !== undefined);
  const outer = joinClass(cls, className, clips ? "overflow-hidden" : undefined);
  if (!wraps) return jsx("div", { ...rest, class: outer, style: { ...style, ...layer.style }, children });
  const perspective = layer.perspective === undefined ? {} : { perspective: layer.perspective };
  return jsx("div", { ...rest, class: outer, style: { ...style, ...layer.clip, ...perspective }, children: jsx("div", { style: layer.style, children }) });
}
