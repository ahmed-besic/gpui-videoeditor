/** Data components: bar and line charts, counters, progress bars. */

import { Easing, interpolate, useTime, useVideo } from "gve";
import type { EasingFunction, GveElement } from "gve";
import { alignLabels, axisLabels, decimalsOf, formatAs, rollPieces, scaleLinear, spreadLabels, ticks } from "./numbers.ts";
import type { NumberFormat } from "./numbers.ts";
import { cx, pct, ramp } from "./shared.ts";
import { Callout } from "./titles.tsx";

/** One labelled value of a chart. */
export type Datum = { label: string; value: number };

/** Props both charts share. */
type ChartProps = {
  /** How values print on the chart and its axis. */
  format?: NumberFormat;
  /** Seconds before the chart animates. Default 0. */
  delay?: number;
  /** About how many gridlines. Default 4. */
  tickCount?: number;
  /** Dark text, gridlines and tags, for a light background. Default false. */
  light?: boolean;
  /** Classes for the chart's root box (size, text color). */
  class?: string;
};

/** The charts' own colors. A prop picks the set rather than `currentColor`, which can't give the
 * value tag its opposite color, nor muted text that `gve check` still tests for contrast. */
const DARK = { text: "text-white", muted: "text-white/70", faint: "text-white/50", line: "bg-white/15", tag: "bg-white text-slate-950", dot: "#020617" };
const LIGHT: typeof DARK = { text: "text-slate-950", muted: "text-slate-950/70", faint: "text-slate-950/60", line: "bg-slate-950/15", tag: "bg-slate-950 text-white", dot: "#ffffff" };

/** Props of `<BarChart>`. */
export type BarChartProps = ChartProps & {
  data: readonly Datum[];
  /** Top of the value axis. Default: a round number above the largest value. Bars start at 0. */
  max?: number;
  /** Seconds each bar takes to grow. Default 0.9. */
  duration?: number;
  /** Seconds between bars. Default 0.12. */
  stagger?: number;
  /** Classes for every bar. Default `bg-sky-400`. */
  barClass?: string;
  /** Index of a bar to draw with `highlightClass` instead. */
  highlight?: number;
  /** Default `bg-amber-400`. */
  highlightClass?: string;
};

/** Gridlines with their labels, as rows positioned over a plot box of height 100%. */
function Grid({ values, at, format, colors }: { values: number[]; at: (value: number) => number; format?: NumberFormat; colors: typeof DARK }): GveElement {
  const labels = axisLabels(values, format);
  return (
    <div class="absolute inset-0">
      {values.map((value, i) => (
        <div class="absolute inset-x-0 h-0" style={{ top: pct(at(value)) }}>
          <div class={cx("absolute left-0 right-0 h-px", colors.line)} />
          <div class={cx("absolute right-full mr-5 -top-5 h-10 w-36 flex items-center justify-end text-2xl tabular-nums", colors.faint)}>
            {labels[i]}
          </div>
        </div>
      ))}
    </div>
  );
}

/** The longest string (digits are tabular, so the longest is the widest). */
const longest = (...texts: string[]): string => texts.reduce((a, b) => (b.length > a.length ? b : a), "");

/**
 * `text` right-aligned over an invisible `widest`, so the box keeps the widest width and a number
 * whose digits change never moves its neighbours.
 */
function Steady({ text, widest, class: cls }: { text: string; widest: string; class?: string }): GveElement {
  return (
    <div class={cx("relative inline-flex tabular-nums", cls)}>
      <span class="text-transparent">{widest}</span>
      <div class="absolute right-0 top-0 whitespace-nowrap">{text}</div>
    </div>
  );
}

/** Data values print with the decimals they need, unless the format says otherwise. */
const withDecimals = (format: NumberFormat | undefined, values: readonly number[]): NumberFormat => ({
  ...format,
  decimals: format?.decimals ?? (format?.compact ? undefined : decimalsOf(values)),
});

/**
 * Vertical bars that grow from zero one after another, with value labels that count up, a value
 * axis with gridlines, and category labels. Fills its parent's width; set the height with `class`.
 * Values should be ≥ 0.
 * @example
 * <BarChart
 *   data={[{ label: "2022", value: 120 }, { label: "2023", value: 340 }, { label: "2024", value: 610 }]}
 *   format={{ prefix: "$", suffix: "k" }}
 *   highlight={2}
 *   class="h-[640px]"
 * />
 */
export function BarChart({
  data,
  format,
  delay = 0,
  tickCount = 4,
  light = false,
  class: cls,
  max,
  duration = 0.9,
  stagger = 0.12,
  barClass = "bg-sky-400",
  highlight,
  highlightClass = "bg-amber-400",
}: BarChartProps): GveElement {
  const t = useTime();
  const colors = light ? LIGHT : DARK;
  const values = ticks(0, max ?? Math.max(0, ...data.map((d) => d.value)), tickCount);
  const top = values[values.length - 1]!;
  const grow = (i: number): number => ramp(t, delay + i * stagger, duration, Easing.out(Easing.cubic));
  // Gridlines fade in just before the bars start.
  const grid = ramp(t, delay - 0.3, 0.5);
  const valueFormat = withDecimals(format, data.map((d) => d.value));
  return (
    <div class={cx("flex flex-col w-full h-[600px] pl-44", colors.text, cls)}>
      <div class="relative flex-1">
        <div class="absolute inset-0" style={{ opacity: grid }}>
          <Grid values={values} at={(v) => 1 - v / top} format={format} colors={colors} />
        </div>
        <div class="absolute inset-0 flex items-end gap-10 px-6">
          {data.map((d, i) => (
            <div class="relative flex-1 h-full flex flex-col justify-end">
              <div
                class={cx("w-full rounded-t-2xl", i === highlight ? highlightClass : barClass)}
                style={{ height: pct((d.value / top) * grow(i)) }}
              />
              <div
                class="absolute inset-x-0 h-12 -mt-16 flex justify-center text-3xl font-bold"
                style={{ top: pct(1 - (d.value / top) * grow(i)), opacity: ramp(t, delay + i * stagger + 0.15, 0.3) }}
              >
                <Steady text={formatAs(d.value * grow(i), d.value, valueFormat)} widest={formatAs(d.value, d.value, valueFormat)} />
              </div>
            </div>
          ))}
        </div>
      </div>
      <div class="flex gap-10 px-6 pt-5 h-16" style={{ opacity: grid }}>
        {data.map((d) => (
          <div class={cx("flex-1 text-center text-2xl truncate", colors.muted)}>{d.label}</div>
        ))}
      </div>
    </div>
  );
}

/** One line of a `<LineChart>` with several. */
export type LineSeries = {
  /** Its name in the legend. */
  name: string;
  /** Any CSS color. */
  color: string;
  data: readonly Datum[];
};

/** What a `<LineChart>` draws: one line from `data`, or several from `series`. */
type LineChartData =
  | {
      data: readonly Datum[];
      /** Any CSS color. Default sky `#38bdf8`. */
      color?: string;
      /** Shade the area under the line. Default true. */
      area?: boolean;
      /** Circle one point with a labelled `<Callout>` once the line is drawn. */
      callout?: { index: number; label: string; color?: string };
      series?: never;
      labels?: never;
    }
  | {
      /** Several lines on one axis. Points with the same label share a column, so a series may start late or end early; one without points is left out. */
      series: readonly LineSeries[];
      /** Every axis label, in order. Needed only when no series has them all. Default: the longest series' labels. */
      labels?: readonly string[];
      data?: never;
      color?: never;
      area?: never;
      callout?: never;
    };

/** Props of `<LineChart>`. */
export type LineChartProps = ChartProps & {
  /** Plot width in px, not counting the axis labels. Default 1400. */
  width?: number;
  /** Plot height in px, not counting the axis labels and the legend. Default 560. */
  height?: number;
  /** Value axis bounds. Default: round numbers around the data. */
  min?: number;
  max?: number;
  /** Seconds the lines take to draw. Default 2. */
  duration?: number;
} & LineChartData;

/** `ys` at `x`, on the straight lines between the points `xs`, `ys`. */
const along = (x: number, xs: number[], ys: number[]): number =>
  xs.length === 1 ? ys[0]! : interpolate(x, xs, ys, { extrapolateLeft: "clamp", extrapolateRight: "clamp" });

/**
 * A line that draws itself left to right (a clip sweeping over one cached SVG), with dots and a shaded area,
 * and a value tag riding the head of the line. Labels sit under each point.
 * With `series`, several lines share the axis: a legend names them, and once they're drawn each one's last value shows at the right.
 * @example
 * <LineChart
 *   data={[{ label: "Jan", value: 12 }, { label: "Feb", value: 18 }, { label: "Mar", value: 31 }]}
 *   format={{ suffix: "%" }}
 *   width={1200}
 *   height={500}
 *   callout={{ index: 2, label: "Launch" }}
 * />
 * @example
 * <LineChart
 *   light
 *   series={[
 *     { name: "Online", color: "#0369a1", data: [{ label: "2023", value: 31 }, { label: "2024", value: 44 }] },
 *     { name: "In store", color: "#b45309", data: [{ label: "2023", value: 48 }, { label: "2024", value: 42 }] },
 *   ]}
 *   format={{ suffix: "%" }}
 * />
 */
export function LineChart({
  format,
  delay = 0,
  tickCount = 4,
  light = false,
  class: cls,
  width = 1400,
  height = 560,
  min,
  max,
  duration = 2,
  ...content
}: LineChartProps): GveElement {
  const t = useTime();
  const colors = light ? LIGHT : DARK;
  const single = content.series ? undefined : content;
  const given = content.series ?? [{ name: "", color: content.color ?? "#38bdf8", data: content.data }];
  const series = given.filter((s) => s.data.length > 0);
  const all = series.flatMap((s) => s.data.map((d) => d.value));
  if (all.length === 0) all.push(0); // No points: only an axis.
  const values = ticks(min ?? Math.min(...all), max ?? Math.max(...all), tickCount);
  const y = scaleLinear([values[0]!, values[values.length - 1]!], [height, 0]);
  const valueFormat = withDecimals(format, all);
  const widest = Math.max(...all.map(Math.abs));
  const print = (value: number): string => formatAs(value, widest, valueFormat);
  const widestText = longest(...all.map(print));
  // Several lines end in a column of values at the right, inside `width`. Its text shrinks when there are too many to fit.
  const pitch = Math.min(40, height / Math.max(1, series.length - 1));
  const fontSize = pitch * 0.7;
  const endWidth = single ? 0 : (widestText.length * 0.65 + 0.5) * fontSize;
  const plotWidth = single ? width : width - endWidth - 24;
  // Points sit in the middle of equal columns, so labels have room at both ends.
  const { labels, columns } = alignLabels(series.map((s) => s.data.map((d) => d.label)), content.labels);
  const x = (column: number): number => ((column + 0.5) / Math.max(1, labels.length)) * plotWidth;
  const [left, right] = [x(0), x(labels.length - 1)];
  // The head sweeps left to right; the drawn chart is revealed by a clip box up to it. The SVG
  // itself never changes, so it's rasterized once, not every frame.
  const hx = left + ramp(t, delay, duration, Easing.inOut(Easing.cubic)) * (right - left);
  const started = t >= delay;
  const lines = series.map(({ color, data }, s) => {
    const points = data.map((d, i) => [x(columns[s]![i]!), y(d.value)] as const);
    const [xs, ys] = [points.map(([px]) => px), points.map(([, py]) => py)];
    return {
      color,
      points,
      last: points[points.length - 1]!,
      lastText: print(data[data.length - 1]!.value),
      path: points.map(([px, py], i) => `${i === 0 ? "M" : "L"}${px} ${py}`).join(""),
      begun: started && hx >= xs[0]! - 1e-6, // `hx` can round to just below the last column.
      head: { left: Math.min(hx, xs[xs.length - 1]!), top: along(hx, xs, ys) },
      value: along(hx, xs, data.map((d) => d.value)),
    };
  });
  const shown = ramp(t, delay - 0.3, 0.5);
  // Room around the plot so dots and the stroke at the top and bottom gridlines aren't clipped.
  const pad = 16;
  const lastY = spreadLabels(lines.map((l) => l.last[1]), pitch, [0, height]);
  const line = single && lines[0];
  const marked = single?.callout && line?.points[single.callout.index];
  const plot = (
    <div class={cx("relative", single && cx("ml-44", colors.text, cls))} style={{ width, height: height + 72 }}>
      <div class="absolute left-0 top-0" style={{ width: plotWidth, height, opacity: shown }}>
        <Grid values={values} at={(v) => y(v) / height} format={format} colors={colors} />
      </div>
      {started && (
        <div class="absolute overflow-hidden" style={{ left: -pad, top: -pad, width: hx + pad, height: height + 2 * pad }}>
          <svg viewBox={`${-pad} ${-pad} ${width + 2 * pad} ${height + 2 * pad}`} class="absolute left-0 top-0" style={{ width: width + 2 * pad, height: height + 2 * pad }}>
            {line && (single.area ?? true) && [
              <defs>
                <linearGradient id="area" x1="0" y1="0" x2="0" y2="1">
                  <stop offset="0" stopColor={line.color} stopOpacity={0.35} />
                  <stop offset="1" stopColor={line.color} stopOpacity={0} />
                </linearGradient>
              </defs>,
              <path d={`${line.path}L${right} ${height}L${left} ${height}Z`} fill="url(#area)" />,
            ]}
            {lines.map(({ path, color }) => (
              <path d={path} fill="none" stroke={color} strokeWidth={6} strokeLinejoin="round" />
            ))}
            {line?.points.map(([px, py]) => (
              <circle cx={px} cy={py} r={9} fill={colors.dot} stroke={line.color} strokeWidth={5} />
            ))}
          </svg>
        </div>
      )}
      {!single && (
        <div class="absolute inset-0" style={{ opacity: ramp(t, delay + duration - 0.1, 0.4) }}>
          <svg viewBox={`0 0 ${width} ${height + 72}`} class="absolute inset-0 size-full">
            {lines.map(({ last, color }, i) => (
              <path d={`M${last[0]} ${last[1]}H${right}L${width - endWidth - 12} ${lastY[i]}`} fill="none" stroke={color} strokeWidth={3} strokeDasharray="3 7" />
            ))}
          </svg>
          {lines.map(({ lastText }, i) => (
            <div
              class="absolute flex items-center whitespace-nowrap font-bold leading-none tabular-nums"
              style={{ left: width - endWidth, top: lastY[i]! - pitch / 2, height: pitch, fontSize }}
            >
              {lastText}
            </div>
          ))}
        </div>
      )}
      {line?.begun && <div class="absolute size-10 -ml-5 -mt-5 rounded-full opacity-25" style={{ ...line.head, backgroundColor: line.color }} />}
      {lines.map(({ begun, head, color }) => begun && (
        <div class={cx("absolute rounded-full", single ? "size-6 -ml-3 -mt-3" : "size-4 -ml-2 -mt-2")} style={{ ...head, backgroundColor: color }} />
      ))}
      {/* The value tag rides above the head, or below it near the top, so it stays inside the chart. */}
      {line && (
        <div
          class={cx("absolute h-14 w-48 -ml-24 flex items-center justify-center rounded-xl text-3xl font-bold", colors.tag)}
          style={{ left: hx, top: line.head.top >= 96 ? line.head.top - 96 : line.head.top + 36, opacity: ramp(t, delay + 0.1, 0.3) }}
        >
          <Steady text={print(line.value)} widest={widestText} />
        </div>
      )}
      {labels.map((label, i) => (
        <div class={cx("absolute h-10 w-48 -ml-24 flex justify-center text-2xl", colors.muted)} style={{ left: x(i), top: height + 24, opacity: shown }}>
          {label}
        </div>
      ))}
      {single?.callout && marked && (
        <Callout
          x={marked[0] - 50}
          y={marked[1] - 50}
          width={100}
          height={100}
          label={single.callout.label}
          color={single.callout.color}
          side={marked[1] < height / 2 ? "bottom" : "top"}
          delay={delay + duration + 0.2}
        />
      )}
    </div>
  );
  if (single) return plot;
  return (
    <div class={cx("flex flex-col gap-10 ml-44", colors.text, cls)} style={{ width }}>
      <div class="flex flex-wrap gap-x-10 gap-y-2 text-2xl" style={{ opacity: shown }}>
        {series.map(({ name, color }) => (
          <div class="flex items-center gap-3 max-w-full">
            <div class="w-8 h-1.5 rounded-full shrink-0" style={{ backgroundColor: color }} />
            <div class="min-w-0">{name}</div>
          </div>
        ))}
      </div>
      {plot}
    </div>
  );
}

/** Props of `<Counter>`. */
export type CounterProps = NumberFormat & {
  /** The number to count to. */
  value: number;
  /** Start value. Default 0. Counting down (`from > value`) rolls digits downwards. */
  from?: number;
  /** Seconds before counting starts. Default 0. */
  delay?: number;
  /** Seconds to count. Default 1.5. */
  duration?: number;
  /** Default ease-out expo: fast, then settling. */
  easing?: EasingFunction;
  /** `count` (default): the number counts smoothly. `roll`: an odometer whose digits roll. */
  mode?: "count" | "roll";
  class?: string;
};

/**
 * A number that counts from `from` to `value`, formatted (separators, decimals, prefix/suffix,
 * compact). It never jiggles: digits are tabular, the decimal count and unit stay those of
 * `value` throughout, and the box keeps the width of the widest value with digits right-aligned.
 * - `mode="count"` (default): the digits change smoothly.
 * - `mode="roll"`: an odometer. The last digit spins; each other digit rolls only while the one to
 *   its right passes from 9 to 0, and lands exactly on its digit at rest.
 * @example
 * <Counter value={1_250_000} prefix="$" compact class="text-9xl text-emerald-400" />
 * <Counter value={12_345} mode="roll" duration={2} class="text-9xl" />
 */
export function Counter({ value, from = 0, delay = 0, duration = 1.5, easing = Easing.out(Easing.expo), mode = "count", class: cls, ...format }: CounterProps): GveElement {
  const current = interpolate(ramp(useTime(), delay, duration, easing), [0, 1], [from, value]);
  const box = cx("text-8xl font-bold text-white", cls);
  const widest = longest(formatAs(from, value, format), formatAs(value, value, format));
  if (mode === "count") return <Steady class={box} text={formatAs(current, value, format)} widest={widest} />;
  return (
    <div class={cx("relative inline-flex tabular-nums", box)}>
      <span class="text-transparent">{widest}</span>
      <div class="absolute right-0 top-0 flex">
        {rollPieces(current, [from, value], format).map((piece) => {
          if (piece.visible <= 0) return null;
          if ("text" in piece) return <span style={{ opacity: piece.visible }}>{piece.text}</span>;
          // A one-digit window over a two-digit strip (the digit and the next), which slides by
          // the fraction of the way between them. At rest the fraction is 0: one exact digit.
          const below = Math.floor(piece.digit + 1e-9);
          const fraction = Math.max(0, piece.digit - below);
          return (
            <div class="relative overflow-hidden" style={{ opacity: piece.visible }}>
              <span class="text-transparent">0</span>
              <div class="absolute left-0 top-0 flex flex-col" style={{ y: pct(-fraction / 2) }}>
                <div>{below % 10}</div>
                {fraction > 0 && <div>{(below + 1) % 10}</div>}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}

/** Props of `<ProgressBar>`. */
export type ProgressBarProps = {
  /** Fixed progress, 0 to 1. Default: fills over `duration` from `delay`. */
  value?: number;
  /** Seconds before it starts filling. Default 0. */
  delay?: number;
  /** Seconds to fill. Default: the whole video. */
  duration?: number;
  /** Classes for the track (size, placement, color). */
  class?: string;
  /** Classes for the fill. Default `bg-sky-400`. */
  barClass?: string;
};

/** Whether `cls` sizes a box's width itself: `w-*`, `size-*`, or insets on both sides. A default
 * `w-full` would win over insets (`inset-x-[8%]` plus `w-full` sticks out on the right). */
const setsWidth = (cls: string): boolean => {
  const has = (prefix: RegExp) => cls.split(/\s+/).some((c) => prefix.test(c));
  return has(/^-?(w-|size-|inset-x-|inset-(?!y-))/) || (has(/^-?left-/) && has(/^-?right-/));
};

/**
 * A rounded bar that fills up: with time by default (a video progress bar), or to a fixed `value`.
 * @example <ProgressBar class="absolute bottom-0 inset-x-0 h-2 rounded-none" />
 */
export function ProgressBar({ value, delay = 0, duration, class: cls, barClass = "bg-sky-400" }: ProgressBarProps): GveElement {
  const t = useTime();
  const length = duration ?? useVideo().duration;
  const progress = value ?? ramp(t, delay, length, Easing.linear);
  return (
    <div class={cx("h-3 rounded-full bg-white/15 overflow-hidden", !setsWidth(cls ?? "") && "w-full", cls)}>
      <div class={cx("h-full rounded-full", barClass)} style={{ width: pct(Math.min(1, Math.max(0, progress))) }} />
    </div>
  );
}
