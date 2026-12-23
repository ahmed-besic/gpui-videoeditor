/** Number helpers for the kit's charts and counters. Pure, no imports. */

/**
 * About `count` evenly spaced "nice" ticks (multiples of 1, 2 or 5 × 10ⁿ) that cover
 * `[min, max]`. The first and last ticks are the chart's domain.
 * @example ticks(0, 87) // [0, 20, 40, 60, 80, 100]
 */
export function ticks(min: number, max: number, count = 5): number[] {
  if (!Number.isFinite(min) || !Number.isFinite(max)) throw new Error(`ticks: min and max must be finite, got ${min} and ${max}`);
  if (max < min) [min, max] = [max, min];
  if (max === min) max = min === 0 ? 1 : min + Math.abs(min);
  const raw = (max - min) / Math.max(1, count);
  const power = 10 ** Math.floor(Math.log10(raw));
  const error = raw / power;
  const step = power * (error >= 7.07 ? 10 : error >= 3.16 ? 5 : error >= 1.41 ? 2 : 1);
  const first = Math.floor(min / step + 1e-9);
  const last = Math.ceil(max / step - 1e-9);
  // Round away float noise (0.1 * 3) to the step's precision.
  const digits = Math.max(0, -Math.floor(Math.log10(step)));
  return Array.from({ length: last - first + 1 }, (_, i) => Number(((first + i) * step).toFixed(digits)));
}

/**
 * A linear map from `domain` to `range`, without clamping.
 * @example const y = scaleLinear([0, 100], [400, 0]); y(25) // 300
 */
export function scaleLinear(domain: readonly [number, number], range: readonly [number, number]): (value: number) => number {
  const [d0, d1] = domain;
  const [r0, r1] = range;
  const span = d1 - d0 || 1;
  return (value) => r0 + ((value - d0) / span) * (r1 - r0);
}

/** Options for `formatNumber`. */
export type NumberFormat = {
  /** Digits after the point. Default 0, or 1 with `compact`. */
  decimals?: number;
  /** Text before the digits, after any minus sign, e.g. `"$"`. */
  prefix?: string;
  /** Text after the digits, e.g. `"%"`. */
  suffix?: string;
  /** Thousands separator. Default `","`; `""` for none. */
  separator?: string;
  /** Shorten with K, M, B, T (`1.2K`), dropping trailing zeros. Default false. */
  compact?: boolean;
};

const UNITS = [
  [1e12, "T"],
  [1e9, "B"],
  [1e6, "M"],
  [1e3, "K"],
] as const;

/** How a number prints: the compact unit it's divided into, and the digits after the point. */
type Shape = { size: number; unit: string; places: number };

function shapeOf(target: number, { decimals, compact = false }: NumberFormat): Shape {
  const places = decimals ?? (compact ? 1 : 0);
  if (!compact) return { size: 1, unit: "", places };
  const magnitude = Math.abs(target);
  // Pick the unit after rounding, so 999,999 reads 1M rather than 1000K.
  const [size, unit] = UNITS.find(([size]) => Number((magnitude / size).toFixed(places)) >= 1) ?? [1, ""];
  // Compact drops trailing zeros: 2.0M reads 2M.
  const fraction = (magnitude / size).toFixed(places).split(".")[1]?.replace(/0+$/, "") ?? "";
  return { size, unit, places: fraction.length };
}

function print(value: number, { size, unit, places }: Shape, { prefix = "", suffix = "", separator = "," }: NumberFormat): string {
  const digits = (Math.abs(value) / size).toFixed(places);
  const [whole = "0", fraction] = digits.split(".");
  const grouped = whole.replace(/\B(?=(\d{3})+(?!\d))/g, separator);
  const sign = value < 0 && Number(digits) !== 0 ? "-" : "";
  return `${sign}${prefix}${grouped}${fraction ? `.${fraction}` : ""}${unit}${suffix}`;
}

/**
 * Formats a number for display, without `Intl` (same output everywhere).
 * @example
 * formatNumber(1234567) // "1,234,567"
 * formatNumber(-0.456, { decimals: 1, suffix: "%" }) // "-0.5%"
 * formatNumber(2_400_000, { compact: true, prefix: "$" }) // "$2.4M"
 */
export function formatNumber(value: number, format: NumberFormat = {}): string {
  return print(value, shapeOf(value, format), format);
}

/**
 * Formats `value` with the unit and decimal count that `target` gets from `formatNumber`, so a
 * number counting toward `target` never adds or drops digits after the point (or its K/M unit).
 * @example formatAs(543_210, 823_000, { compact: true, prefix: "$" }) // "$543K", like "$823K"
 */
export function formatAs(value: number, target: number, format: NumberFormat = {}): string {
  return print(value, shapeOf(target, format), format);
}

/**
 * Axis labels for `values` (evenly spaced ticks) that all share one unit and enough decimals to
 * tell neighbours apart: 0.4 to 1.7 % gives 0.0%, 0.5%, 1.0% … rather than 0%, 1%, 1%, 2%.
 * @example axisLabels(ticks(0, 2.4e6), { compact: true, prefix: "$" }) // ["$0.0M", "$0.5M", … "$2.5M"]
 */
export function axisLabels(values: readonly number[], format: NumberFormat = {}): string[] {
  const top = Math.max(0, ...values.map(Math.abs));
  const { size, unit } = shapeOf(top, { ...format, decimals: 0 });
  const step = values.length > 1 ? Math.abs(values[1]! - values[0]!) : 1;
  const places = format.decimals ?? Math.max(0, Math.ceil(-Math.log10(step / size) - 1e-9));
  return values.map((value) => print(value, { size, unit, places }, format));
}

/** @internal Digits after the point that `values` need (at most 3): 2 for [1.2, 3, 4.75]. */
export function decimalsOf(values: readonly number[]): number {
  return Math.max(0, ...values.map((value) => (Number(value.toFixed(3)).toString().split(".")[1] ?? "").length));
}

/**
 * @internal Moves label centres apart until they're at least `gap` from each other, as little as possible and
 * within `[min, max]` (which must fit them all). Keeps their order.
 * @example spreadLabels([100, 100, 300], 40, [0, 400]) // [80, 120, 300]
 */
export function spreadLabels(wanted: readonly number[], gap: number, [min, max]: readonly [number, number]): number[] {
  const order = wanted.map((_, i) => i).sort((a, b) => wanted[a]! - wanted[b]!);
  // Groups of touching labels, each centred on where its labels want to be.
  const groups: { ids: number[]; top: number }[] = [];
  for (const id of order) {
    let ids = [id];
    let top = Math.min(max, Math.max(min, wanted[id]!));
    for (let above = groups.at(-1); above && above.top + above.ids.length * gap > top; above = groups.at(-1)) {
      groups.pop();
      ids = [...above.ids, ...ids];
      const middle = ids.reduce((sum, i) => sum + wanted[i]!, 0) / ids.length;
      const height = (ids.length - 1) * gap;
      top = Math.max(min, Math.min(max - height, middle - height / 2));
    }
    groups.push({ ids, top });
  }
  const placed = [...wanted];
  for (const { ids, top } of groups) ids.forEach((id, i) => (placed[id] = top + i * gap));
  return placed;
}

/**
 * @internal One shared row of labels for several series, and the column of each of their points. Points with
 * the same label share a column; a label repeated within a series (J F M A M J J) matches by occurrence.
 * @example alignLabels([["2023", "2024"], ["2022", "2023"]]) // labels 2022 2023 2024, columns [[1, 2], [0, 1]]
 */
export function alignLabels(series: readonly (readonly string[])[]): { labels: string[]; columns: number[][] } {
  const keyed = series.map((labels) => {
    const seen = new Map<string, number>();
    return labels.map((label) => {
      const nth = seen.get(label) ?? 0;
      seen.set(label, nth + 1);
      return `${nth} ${label}`;
    });
  });
  let row: string[] = [];
  let columnOf = new Map<string, number>();
  // The longest series sets the order; the others add what it lacks next to the labels they share.
  for (const keys of [...keyed].sort((a, b) => b.length - a.length)) {
    const shared = keys.find((key) => columnOf.has(key));
    let copied = shared === undefined ? row.length : columnOf.get(shared)!;
    const merged = row.slice(0, copied);
    for (const key of keys) {
      const column = columnOf.get(key);
      if (column === undefined) merged.push(key);
      else if (column < copied) throw new Error(`alignLabels: two series have "${key.slice(key.indexOf(" ") + 1)}" in a different order`);
      else {
        merged.push(...row.slice(copied, column + 1));
        copied = column + 1;
      }
    }
    row = [...merged, ...row.slice(copied)];
    columnOf = new Map(row.map((key, i) => [key, i]));
  }
  return { labels: row.map((key) => key.slice(key.indexOf(" ") + 1)), columns: keyed.map((keys) => keys.map((key) => columnOf.get(key)!)) };
}

/** @internal One piece of a rolling counter: a digit column at a continuous `digit` position (0–10, where 10 is 0 again), or static text. */
export type RollPiece = { digit: number; visible: number } | { text: string; visible: number };

/**
 * @internal The pieces of an odometer showing `value`, laid out for every value in `range` (the end of the
 * range sets the unit and decimals, as in `formatAs`). The last digit turns continuously; every
 * other digit only turns while the one to its right rolls from 9 to 0, so at rest each digit sits
 * exactly on a whole number. A leading digit fades (`visible`) in while it first rolls from 0 to 1.
 * @example rollPieces(19.5, [0, 100]) // tens at 1.5 (mid-carry), ones at 9.5; the hundreds aren't shown yet
 */
export function rollPieces(value: number, range: readonly [number, number], format: NumberFormat = {}): RollPiece[] {
  const shape = shapeOf(range[1], format);
  const scale = 10 ** shape.places;
  const units = Math.round((Math.abs(value) / shape.size) * scale * 1e6) / 1e6;
  const wholeDigits = (n: number): number => Math.floor(Math.abs(n) / shape.size).toString().length;
  const columns = Math.max(...range.map(wholeDigits), wholeDigits(value)) + shape.places;
  const { prefix = "", suffix = "", separator = "," } = format;
  const pieces: RollPiece[] = [];
  if (value < 0 && units !== 0) pieces.push({ text: "-", visible: 1 });
  if (prefix) pieces.push({ text: prefix, visible: 1 });
  for (let k = columns - 1; k >= 0; k--) {
    const step = 10 ** k;
    const carry = Math.min(1, Math.max(0, (units % step) - (step - 1)));
    const digit = (Math.floor(units / step) % 10) + carry;
    // The integer ones digit and the decimals always show; higher digits once the value reaches them.
    const visible = k <= shape.places || units >= step ? 1 : carry;
    pieces.push({ digit, visible });
    const whole = k - shape.places;
    if (whole > 0 && whole % 3 === 0 && separator) pieces.push({ text: separator, visible });
    if (k === shape.places && shape.places > 0) pieces.push({ text: ".", visible: 1 });
  }
  if (shape.unit || suffix) pieces.push({ text: shape.unit + suffix, visible: 1 });
  return pieces;
}
