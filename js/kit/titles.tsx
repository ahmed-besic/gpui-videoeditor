/** Text and highlight components: title cards, lower thirds, kinetic type, logo reveals, callouts. */

import { Easing, linearTiming, splitChars, splitWords, spring, Transition, useTime, wipe } from "gve";
import type { Child, GveElement, Style } from "gve";
import { cx, ramp } from "./shared.ts";

/** Props of `<TitleCard>`. */
export type TitleCardProps = {
  title: string;
  subtitle?: string;
  /** A short label above the title. */
  eyebrow?: string;
  /** Seconds before the first line enters. Default 0. */
  delay?: number;
  /** Classes for the full-frame layer (alignment, padding, colors). */
  class?: string;
  titleClass?: string;
  subtitleClass?: string;
};

/** Rise and fade in, `start` seconds into the scene. */
function rise(t: number, start: number, distance = 48): Style {
  return { opacity: ramp(t, start, 0.5), y: (1 - ramp(t, start, 0.8)) * distance };
}

/**
 * A full-frame title: eyebrow, title and subtitle rise in one after another.
 * @example
 * <Sequence duration={3}>
 *   <TitleCard eyebrow="Chapter 1" title="Ship faster" subtitle="A video in one file" class="bg-slate-950" />
 * </Sequence>
 */
export function TitleCard({ title, subtitle, eyebrow, delay = 0, class: cls, titleClass, subtitleClass }: TitleCardProps): GveElement {
  const t = useTime();
  const lines = [eyebrow, title, subtitle];
  const start = (line: number): number => delay + lines.slice(0, line).filter(Boolean).length * 0.15;
  return (
    <div class={cx("absolute inset-0 flex flex-col items-center justify-center gap-6 px-[8%] text-center text-white", cls)}>
      {eyebrow && (
        <div class="text-2xl font-semibold uppercase tracking-widest text-sky-400" style={rise(t, start(0), 24)}>
          {eyebrow}
        </div>
      )}
      <div class={cx("text-8xl font-bold leading-tight", titleClass)} style={rise(t, start(1))}>
        {title}
      </div>
      {subtitle && (
        <div class={cx("text-4xl text-white/70", subtitleClass)} style={rise(t, start(2), 32)}>
          {subtitle}
        </div>
      )}
    </div>
  );
}

/** Props of `<LowerThird>`. */
export type LowerThirdProps = {
  name: string;
  role?: string;
  /** Classes for the accent bar. Default `bg-sky-400`. */
  accentClass?: string;
  /** Classes for the positioned box (placement, colors). */
  class?: string;
};

/**
 * A name and role bar that wipes in from the left when its sequence starts and back out when
 * it ends. Put it in a `<Sequence>` to set when it shows.
 * @example
 * <Sequence from={2} duration={4}>
 *   <LowerThird name="Ada Lovelace" role="Analyst, Engine Co." />
 * </Sequence>
 */
export function LowerThird({ name, role, accentClass = "bg-sky-400", class: cls }: LowerThirdProps): GveElement {
  const t = useTime();
  return (
    <Transition
      in={wipe({ direction: "from-left" })}
      out={wipe({ direction: "from-left" })}
      timing={linearTiming({ duration: 0.6, easing: Easing.out(Easing.cubic) })}
      class={cx("absolute left-[6%] bottom-[12%] rounded-r-2xl text-white", cls)}
    >
      <div class="flex">
        <div class={cx("w-3", accentClass)} />
        <div class="flex flex-col gap-1 px-8 py-5 bg-slate-950/85 rounded-r-2xl">
          <div class="text-5xl font-bold">{name}</div>
          {role && (
            <div class="text-3xl text-white/70" style={{ opacity: ramp(t, 0.3, 0.5) }}>
              {role}
            </div>
          )}
        </div>
      </div>
    </Transition>
  );
}

/** Props of `<KineticText>`. */
export type KineticTextProps = {
  text: string;
  /** Animate each word or each letter. Default `"word"`. */
  by?: "word" | "letter";
  /** `rise` (slide up and fade), `fade`, or `pop` (spring up from small; needs scale). Default `"rise"`. */
  effect?: "rise" | "fade" | "pop";
  /** Seconds between pieces. Default 0.08 per word, 0.03 per letter. */
  stagger?: number;
  /** Seconds before the first piece. Default 0. */
  delay?: number;
  /** Classes for the wrapping line box (size, weight, color, alignment). */
  class?: string;
};

function piece(effect: NonNullable<KineticTextProps["effect"]>, t: number): Style {
  switch (effect) {
    case "fade":
      return { opacity: ramp(t, 0, 0.5, Easing.inOut(Easing.quad)) };
    case "rise":
      return { opacity: ramp(t, 0, 0.35), y: (1 - ramp(t, 0, 0.6)) * 60 };
    case "pop":
      return { opacity: ramp(t, 0, 0.15), scale: spring({ t, from: 0.3, config: { damping: 14, stiffness: 180 } }) };
  }
}

/**
 * Text that enters piece by piece: per word or per letter, rising, fading or popping in.
 * Lines wrap like normal text.
 * @example
 * <KineticText text="Make videos with code" by="letter" effect="rise" class="text-8xl" />
 */
export function KineticText({ text, by = "word", effect = "rise", stagger, delay = 0, class: cls }: KineticTextProps): GveElement {
  const t = useTime();
  const each = stagger ?? (by === "word" ? 0.08 : 0.03);
  let index = 0;
  // Pieces are numbered in reading order, across words.
  const next = (): { style: Style } => ({ style: piece(effect, t - delay - index++ * each) });
  const box = cx("flex flex-wrap justify-center text-7xl font-bold leading-tight text-white", cls);
  if (by === "word") return <div class={box}>{splitWords(text, next)}</div>;
  const words = text.split(/\s+/).filter(Boolean);
  return (
    <div class={box}>
      {words.map((word, i) => (
        <div class="flex">
          {splitChars(i < words.length - 1 ? `${word} ` : word, next)}
        </div>
      ))}
    </div>
  );
}

/** Props of `<LogoReveal>`. */
export type LogoRevealProps = {
  /** Image file (PNG, JPG, SVG …), project-relative. Or pass the logo as children (e.g. inline `<svg>`). */
  src?: string;
  children?: Child;
  /** A name or tagline under the logo. */
  title?: string;
  /** Seconds before the reveal. Default 0. */
  delay?: number;
  /** Classes for the `<img>` from `src`. Default `h-48`. */
  logoClass?: string;
  /** Classes for the full-frame layer. */
  class?: string;
};

/**
 * Reveals a logo: it scales up from 60% while fading in, an accent line grows under it, then
 * the title rises in.
 * @example
 * <LogoReveal src="logo.svg" title="Acme Cloud" />
 */
export function LogoReveal({ src, children, title, delay = 0, logoClass = "h-48", class: cls }: LogoRevealProps): GveElement {
  const t = useTime() - delay;
  const s = spring({ t, config: { damping: 14, stiffness: 120 } });
  return (
    <div class={cx("absolute inset-0 flex flex-col items-center justify-center gap-10 text-white", cls)}>
      <div style={{ opacity: ramp(t, 0, 0.4), scale: 0.6 + 0.4 * s }}>{src ? <img src={src} class={logoClass} /> : children}</div>
      <div class="h-1 rounded-full bg-sky-400" style={{ width: 240 * ramp(t, 0.35, 0.7, Easing.inOut(Easing.cubic)) }} />
      {title && (
        <div class="text-6xl font-bold" style={rise(t, 0.55, 32)}>
          {title}
        </div>
      )}
    </div>
  );
}

/** Props of `<Callout>`. Coordinates are px in the positioned parent (usually the frame). */
export type CalloutProps = {
  x: number;
  y: number;
  width: number;
  height: number;
  /** Text on the tag next to the box. */
  label?: string;
  /** Where the tag sits. Default `"top"`. */
  side?: "top" | "bottom";
  /** Any CSS color. Default amber `#fbbf24`. */
  color?: string;
  /** Seconds before the box starts drawing. Default 0. */
  delay?: number;
  class?: string;
};

/** A rounded rectangle path, starting at the top-left corner and running clockwise. */
function roundedRect(x: number, y: number, w: number, h: number, r: number): string {
  const [right, bottom] = [x + w, y + h];
  return `M${x + r} ${y}H${right - r}A${r} ${r} 0 0 1 ${right} ${y + r}V${bottom - r}A${r} ${r} 0 0 1 ${right - r} ${bottom}H${x + r}A${r} ${r} 0 0 1 ${x} ${bottom - r}V${y + r}A${r} ${r} 0 0 1 ${x + r} ${y}Z`;
}

/**
 * Highlights a region: a rounded box draws itself around it, then a tag with a pointer
 * line pops in above (or below) it.
 * @example
 * <Callout x={1180} y={420} width={420} height={160} label="New in v2" />
 */
export function Callout({ x, y, width, height, label, side = "top", color = "#fbbf24", delay = 0, class: cls }: CalloutProps): GveElement {
  const t = useTime() - delay;
  const pad = 6;
  const draw = ramp(t, 0, 0.7, Easing.inOut(Easing.cubic));
  const tag = ramp(t, 0.55, 0.35);
  const lift = (1 - tag) * 16 * (side === "top" ? 1 : -1);
  const pointer = <div class="w-1 h-8 ml-10" style={{ backgroundColor: color }} />;
  const box = (
    <div class="text-3xl font-bold text-slate-950 px-5 py-2 rounded-xl self-start whitespace-nowrap" style={{ backgroundColor: color }}>
      {label}
    </div>
  );
  return (
    <div class={cx("absolute", cls)} style={{ left: x - pad, top: y - pad, width: width + 2 * pad, height: height + 2 * pad }}>
      <svg viewBox={`0 0 ${width + 2 * pad} ${height + 2 * pad}`} class="absolute inset-0 size-full">
        <path
          d={roundedRect(pad, pad, width, height, 18)}
          fill="none"
          stroke={color}
          strokeWidth={5}
          pathLength={1}
          strokeDasharray="1 1"
          strokeDashoffset={1 - draw}
        />
      </svg>
      {label && (
        <div
          class={cx("absolute left-0 flex flex-col", side === "top" ? "bottom-full" : "top-full")}
          style={{ opacity: tag, y: lift }}
        >
          {side === "top" ? [box, pointer] : [pointer, box]}
        </div>
      )}
    </div>
  );
}
