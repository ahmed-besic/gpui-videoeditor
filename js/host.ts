/**
 * The host side of a scene: determinism and the per-frame entry point. Imported
 * by the Rust runtime before the scene module, so the globals below are in place
 * before any scene code runs.
 */

import { prng } from "./animation.ts";
import { render } from "./jsx-runtime.ts";
import type { Component, VideoInfo } from "./jsx-runtime.ts";

/** Provided by Rust: writes one line to stderr, prefixed `[scene]`. */
declare const __gve_print: (line: string) => void;

// Frozen clock: `Date.now()` and `new Date()` are the epoch. Time zone: always UTC, so
// local-time methods equal their UTC twins on every machine.
const RealDate = Date;
const proto = RealDate.prototype;
for (const unit of ["FullYear", "Month", "Date", "Day", "Hours", "Minutes", "Seconds", "Milliseconds"]) {
  Reflect.set(proto, `get${unit}`, Reflect.get(proto, `getUTC${unit}`));
  if (unit !== "Day") Reflect.set(proto, `set${unit}`, Reflect.get(proto, `setUTC${unit}`));
}
for (const name of ["toString", "toDateString", "toTimeString", "toLocaleString", "toLocaleDateString", "toLocaleTimeString"]) {
  Reflect.set(proto, name, proto.toUTCString);
}
proto.getTimezoneOffset = () => 0;
// Strings without an offset (e.g. "2024-01-01T12:00") parse as UTC, not local time.
const nativeParse = RealDate.parse;
const parse = (text: string): number => {
  const utc = nativeParse(`${text}Z`);
  return Number.isNaN(utc) ? nativeParse(text) : utc;
};
RealDate.now = () => 0;
RealDate.parse = parse;
globalThis.Date = new Proxy(RealDate, {
  construct: (target, args, newTarget) => {
    const [first] = args;
    const time: unknown =
      args.length === 0 ? 0 : args.length > 1 ? Reflect.apply(RealDate.UTC, undefined, args) : typeof first === "string" ? parse(first) : first;
    return Reflect.construct(target, [time], newTarget);
  },
  apply: () => new RealDate(0).toUTCString(),
});
// Scenes see no wall clock and nothing that depends on GC timing.
for (const name of ["performance", "WeakRef", "FinalizationRegistry"]) Reflect.deleteProperty(globalThis, name);

// Seeded randomness, reseeded per frame from the frame index.
let next = prng("frame:0");
Math.random = () => next();

const format = (value: unknown): string => {
  if (typeof value === "string") return value;
  if (value instanceof Error) return value.stack ? `${value}\n${value.stack}` : String(value);
  try {
    return JSON.stringify(value) ?? String(value);
  } catch {
    return String(value);
  }
};
const print = (...args: unknown[]): void => __gve_print(args.map(format).join(" "));
Object.assign(globalThis, { console: { log: print, info: print, warn: print, error: print, debug: print } });

/**
 * Renders time `t` (seconds) of `component` to the JSON node tree, as part of the output frame at
 * `frameT` (a motion blur subframe; otherwise `frameT` is `t`).
 */
export function frame(component: Component, t: number, video: VideoInfo, frameT: number): string {
  return JSON.stringify(frameNode(component, t, video, frameT));
}

/**
 * Renders time `t` (seconds) of `component` directly to the plain node tree (decoded in Rust
 * without a JSON round-trip).
 */
export function frameNode(component: Component, t: number, video: VideoInfo, frameT: number): ReturnType<typeof render> {
  next = prng(`frame:${Math.floor(frameT * video.fps + 1e-6)}`);
  return render(component, t, video, frameT);
}
