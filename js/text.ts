/** Text and data helpers: typewriter reveals, per-word and per-letter pieces, CSV. */

import { jsx } from "./jsx-runtime.ts";
import type { CommonProps, GveElement } from "./jsx-runtime.ts";

// Code points that attach to the character before them: combining marks (including variation
// selectors and keycaps), zero-width joiners, skin-tone modifiers and emoji tag characters.
const EXTEND = /^[\p{M}\u200D\u{1F3FB}-\u{1F3FF}\u{E0020}-\u{E007F}]$/u;
const REGIONAL_INDICATOR = /^[\u{1F1E6}-\u{1F1FF}]$/u;

/**
 * @internal Splits text into user-perceived characters (QuickJS has no `Intl.Segmenter`). Covers
 * combining marks, variation selectors, skin tones, ZWJ sequences, flags and CRLF.
 */
export function graphemes(text: string): string[] {
  const out: string[] = [];
  for (const char of text) {
    const last = out[out.length - 1];
    const joins =
      last !== undefined &&
      (EXTEND.test(char) ||
        last.endsWith("\u200D") ||
        (last === "\r" && char === "\n") ||
        // A flag is a pair of regional indicators: join only onto a lone one.
        (REGIONAL_INDICATOR.test(char) && REGIONAL_INDICATOR.test(last)));
    if (joins) out[out.length - 1] = last + char;
    else out.push(char);
  }
  return out;
}

/**
 * The part of `text` typed `t` seconds in, at `cps` characters per second (default 20). Emoji,
 * flags and accented letters count as one character.
 * @example <p class="font-mono text-4xl">{typewriter("Hello, world", useTime(), { cps: 12 })}</p>
 */
export function typewriter(text: string, t: number, { cps = 20 }: { cps?: number } = {}): string {
  return graphemes(text)
    .slice(0, Math.max(0, Math.floor(t * cps + 1e-6)))
    .join("");
}

/** Props for one piece from `splitWords`/`splitChars`. */
export type PieceProps = Omit<CommonProps, "children">;

const NBSP = "\u00A0";

/**
 * Splits `text` into one keyed `<span>` per word, styled by `props(word, index)`. Each word but
 * the last keeps a trailing non-breaking space, so words stay apart at any font size. Put them in
 * a `flex flex-wrap` parent to animate them (spans inside a line of text only take text styles).
 * @example
 * <div class="flex flex-wrap text-7xl font-bold">
 *   {splitWords("Ship it faster", (word, i) => ({ style: { opacity: interpolate(t, [i * 0.15, i * 0.15 + 0.3], [0, 1], { extrapolateLeft: "clamp", extrapolateRight: "clamp" }) } }))}
 * </div>
 */
export function splitWords(text: string, props?: (word: string, index: number) => PieceProps): GveElement[] {
  const words = text.split(/\s+/).filter(Boolean);
  return words.map((word, i) => jsx("span", { ...props?.(word, i), children: i < words.length - 1 ? word + NBSP : word }, i));
}

/**
 * Splits `text` into one keyed `<span>` per character, styled by `props(char, index)`. Emoji,
 * flags and accented letters stay whole.
 * Whitespace becomes a non-breaking space so it keeps its width. Use a `flex` parent to animate them.
 * @example
 * <div class="flex text-8xl font-bold">
 *   {splitChars("WOW", (_, i) => ({ style: { y: spring({ t, delay: i * 0.05 }) * -40 } }))}
 * </div>
 */
export function splitChars(text: string, props?: (char: string, index: number) => PieceProps): GveElement[] {
  return graphemes(text).map((char, i) => jsx("span", { ...props?.(char, i), children: /\s/.test(char) ? NBSP : char }, i));
}

// A plain number, but not one with a leading zero ("007", "00"), which is usually an identifier.
const NUMBER = /^[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?$/i;
const LEADING_ZERO = /^[+-]?0\d/;

type Field = { text: string; quoted: boolean };

/** RFC 4180 records: quoted fields may hold commas, `""` and line breaks. */
function records(text: string): Field[][] {
  const rows: Field[][] = [];
  let row: Field[] = [];
  let field: Field = { text: "", quoted: false };
  let inQuotes = false;
  const endField = (): void => {
    row.push(field);
    field = { text: "", quoted: false };
  };
  for (let i = text.charCodeAt(0) === 0xfeff ? 1 : 0; i < text.length; i++) {
    const c = text[i]!;
    if (inQuotes) {
      if (c !== '"') field.text += c;
      else if (text[i + 1] === '"') field.text += text[i++];
      else inQuotes = false;
    } else if (c === '"') {
      inQuotes = field.quoted = true;
    } else if (c === ",") {
      endField();
    } else if (c === "\n" || c === "\r") {
      if (c === "\r" && text[i + 1] === "\n") i++;
      endField();
      rows.push(row);
      row = [];
    } else {
      field.text += c;
    }
  }
  if (inQuotes) throw new Error("parseCSV: a quoted field is never closed");
  if (field.text !== "" || field.quoted || row.length > 0) {
    endField();
    rows.push(row);
  }
  // Blank lines aren't records (but a quoted empty field is).
  return rows.filter((r) => r.length > 1 || r[0]!.text !== "" || r[0]!.quoted);
}

/**
 * Parses CSV (RFC 4180) with a header row into one object per row. Values stay strings unless
 * `{ numbers: true }`, which turns unquoted numeric fields into numbers (except ones with a
 * leading zero, like `"007"`, which stay strings). Missing fields are `""`.
 * @example
 * import csv from "./sales.csv"
 * const rows = parseCSV(csv, { numbers: true }) // [{ month: "Jan", revenue: 1200 }, …]
 */
export function parseCSV(text: string, options: { numbers: true }): Record<string, string | number>[];
export function parseCSV(text: string, options?: { numbers?: false }): Record<string, string>[];
export function parseCSV(text: string, options?: { numbers?: boolean }): Record<string, string | number>[];
export function parseCSV(text: string, { numbers = false }: { numbers?: boolean } = {}): Record<string, string | number>[] {
  const [header = [], ...rows] = records(text);
  const value = ({ text, quoted }: Field): string | number => {
    const trimmed = text.trim();
    return numbers && !quoted && NUMBER.test(trimmed) && !LEADING_ZERO.test(trimmed) ? Number(trimmed) : text;
  };
  return rows.map((row) => Object.fromEntries(header.map(({ text: key }, i) => [key, value(row[i] ?? { text: "", quoted: false })])));
}
