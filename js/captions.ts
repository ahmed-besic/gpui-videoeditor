/**
 * Captions: SRT/VTT parsing, word timing, pages, and the `<Captions>` component.
 * Word-level timestamps (`Word[]`, e.g. from a transcriber's JSON) are the native input.
 * All times are in seconds.
 */

import { interpolate, spring } from "./animation.ts";
import { jsx, useTime, useVideo } from "./jsx-runtime.ts";
import type { CommonProps, GveElement } from "./jsx-runtime.ts";
import { graphemes } from "./text.ts";

/** One subtitle cue, in seconds. Text keeps line breaks; markup tags are stripped. */
export type Cue = { start: number; end: number; text: string };

/** One spoken word with its timing, in seconds. The input of `paginate` and `<Captions>`. */
export type Word = { text: string; start: number; end: number };

// `00:01:02,345`, `01:02.345` (VTT may omit hours), or without the fraction.
const STAMP = String.raw`(?:\d+:)?\d{1,2}:\d{1,2}(?:[,.]\d+)?`;
const TIMING = new RegExp(String.raw`^\s*(${STAMP})\s*-->\s*(${STAMP})`);

function seconds(stamp: string): number {
  const [clock = "", fraction = "0"] = stamp.split(/[,.]/);
  return clock.split(":").reduce((total, part) => total * 60 + Number(part), 0) + Number(`0.${fraction}`);
}

const ENTITIES: Record<string, string> = { "&amp;": "&", "&lt;": "<", "&gt;": ">", "&nbsp;": "\u00A0" };

// Real markup only, so text like `a<b and b>c` survives: SRT/VTT style tags (`<i>`, `</b>`,
// `<c.yellow>`, `<v Roger>`, `<font color="red">`), VTT timestamps (`<00:01.000>`) and `{\an8}`.
const MARKUP = /<\/?(?:[bciu]|ruby|rt)(?:\.[^\s>]*)?>|<\/?(?:v|lang|font)(?:[.\s][^>]*)?>|<(?:\d+:)?\d+:\d+[.,]\d+>|\{\\[^}]*\}/gi;

/** Strips markup, then decodes entities. */
function clean(text: string): string {
  return text
    .replace(MARKUP, "")
    .replace(/&(amp|lt|gt|nbsp);/g, (entity) => ENTITIES[entity] ?? entity)
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean)
    .join("\n");
}

/** Shared by SRT and VTT: a timing line starts a cue, a blank line ends it, anything else outside a cue is skipped. */
function parseCues(text: string): Cue[] {
  const cues: { start: number; end: number; lines: string[] }[] = [];
  let current: string[] | undefined;
  for (const line of text.replace(/^\uFEFF/, "").split(/\r\n|\r|\n/)) {
    const timing = TIMING.exec(line);
    if (timing) {
      // A cue number with no blank line before it belongs to this cue, not the last one's text.
      if (current && /^\d+$/.test(current[current.length - 1]?.trim() ?? "")) current.pop();
      current = [];
      cues.push({ start: seconds(timing[1]!), end: seconds(timing[2]!), lines: current });
    } else if (line.trim() === "") {
      current = undefined;
    } else {
      current?.push(line);
    }
  }
  return cues.map(({ start, end, lines }) => ({ start, end, text: clean(lines.join("\n")) }));
}

/**
 * Parses SubRip (`.srt`) subtitles into cues, in seconds. Tolerates a BOM, CRLF, `.` or `,`
 * before the milliseconds, and missing cue numbers.
 * @example
 * import subs from "./subs.srt"
 * const words = cuesToWords(parseSRT(subs))
 */
export function parseSRT(text: string): Cue[] {
  return parseCues(text);
}

/**
 * Parses WebVTT (`.vtt`) subtitles into cues, in seconds. Skips the header, NOTE/STYLE/REGION
 * blocks, cue ids and cue settings.
 * @example
 * import subs from "./subs.vtt"
 * const words = cuesToWords(parseVTT(subs))
 */
export function parseVTT(text: string): Cue[] {
  return parseCues(text);
}

/**
 * Splits cues into words, sharing each cue's time among its words by character count.
 * Use real word timestamps instead when you have them.
 * @example const words = cuesToWords(parseSRT(subs))
 */
export function cuesToWords(cues: readonly Cue[]): Word[] {
  return cues.flatMap(({ start, end, text }) => {
    const words = text.split(/\s+/).filter(Boolean);
    const total = words.reduce((sum, word) => sum + graphemes(word).length, 0);
    // The same expression for one word's end and the next one's start, and exactly `end` at the end.
    const at = (chars: number): number => (chars === total ? end : start + ((end - start) * chars) / total);
    let chars = 0;
    return words.map((text) => {
      const from = at(chars);
      chars += graphemes(text).length;
      return { text, start: from, end: at(chars) };
    });
  });
}

/** Options for `paginate`. */
export type PaginateOptions = {
  /** Most characters on a page, counting spaces. Default 32. */
  maxChars?: number;
  /** Most words on a page. Default: no limit. */
  maxWords?: number;
  /** A pause longer than this many seconds starts a new page. Default 0.6. */
  maxGap?: number;
};

/** A group of words shown together. `end` is when it leaves the screen. */
export type Page = { start: number; end: number; text: string; words: Word[] };

/** What it costs to end a page after this word. */
function breakCost(word: string): number {
  if (/[.?!…。！？]\p{P}*$/u.test(word)) return 0;
  if (/[,:;、，：；]\p{P}*$/u.test(word)) return 60; // a comma is a weaker break than a sentence's end
  return word.length > 4 ? 100 : 130; // short words (a, the, your) lead into the next one
}

/**
 * Groups words into as few caption pages as the limits allow, breaking after punctuation and into
 * even lengths where it can. A page stays up until the next one starts, unless there's
 * a pause longer than `maxGap`; then it leaves when its last word ends.
 * @example const pages = paginate(words, { maxChars: 20 })
 */
export function paginate(words: readonly Word[], { maxChars = 32, maxWords = Infinity, maxGap = 0.6 }: PaginateOptions = {}): Page[] {
  const spoken = words
    .map((word) => {
      const text = word.text.trim();
      return text === word.text ? word : { ...word, text };
    })
    .filter((word) => word.text !== "");
  // best[i] covers the first i words in the fewest pages, at the least cost; its last page starts at word `from`.
  const best = [{ pages: 0, cost: 0, from: 0 }];
  const offsets = [0]; // where each word starts in the whole text
  let earliest = 0; // the first word that fits on a page ending with word i
  spoken.forEach((word, i) => {
    const next = offsets[i]! + word.text.length + 1;
    offsets.push(next);
    const charsFrom = (from: number): number => next - 1 - offsets[from]!;
    if (i > 0 && word.start - spoken[i - 1]!.end > maxGap) earliest = i;
    while (earliest < i && (charsFrom(earliest) > maxChars || i - earliest >= maxWords)) earliest++;
    const before = best[earliest]!.pages;
    const last = { pages: before + 1, cost: Infinity, from: earliest };
    for (let from = earliest; from <= i && best[from]!.pages === before; from++) {
      const chars = charsFrom(from);
      const alone = from === i && chars < maxChars / 2 ? 1e6 : 0; // one short word, only when nothing else fits
      // Over a fixed number of pages, the squares add up to least when the lengths are even.
      const cost = best[from]!.cost + chars ** 2 + alone;
      if (cost < last.cost) {
        last.cost = cost;
        last.from = from;
      }
    }
    last.cost += breakCost(word.text);
    best.push(last);
  });
  const groups: Word[][] = [];
  for (let end = spoken.length; end > 0; end = best[end]!.from) groups.push(spoken.slice(best[end]!.from, end));
  groups.reverse();
  return groups.map((words, i) => {
    const last = words[words.length - 1]!;
    const next = groups[i + 1]?.[0];
    return {
      start: words[0]!.start,
      end: next && next.start - last.end <= maxGap ? next.start : last.end,
      text: words.map((word) => word.text).join(" "),
      words,
    };
  });
}

// A pure cache: same words array and options, same pages. Long transcripts aren't re-paginated every frame.
const pageCache = new WeakMap<readonly Word[], Map<string, Page[]>>();

function pagesOf(words: readonly Word[], options: PaginateOptions): Page[] {
  let byOptions = pageCache.get(words);
  if (!byOptions) pageCache.set(words, (byOptions = new Map()));
  const key = `${options.maxChars},${options.maxWords},${options.maxGap}`;
  let pages = byOptions.get(key);
  if (!pages) byOptions.set(key, (pages = paginate(words, options)));
  return pages;
}

/** How `<Captions>` animates. */
export type CaptionLook = "karaoke" | "pop" | "line" | "box" | "typewriter";

/** Props of `<Captions>`. */
export type CaptionsProps = Omit<CommonProps, "children"> &
  PaginateOptions & {
    /** Word timings in seconds, relative to the enclosing sequence. */
    words: readonly Word[];
    /** Default `"karaoke"`. */
    look?: CaptionLook;
    /** Classes for the current word (karaoke, pop, box). Defaults: karaoke `text-yellow-300`, box `bg-violet-600`. */
    highlightClass?: string;
  };

const CONTAINER = "absolute inset-x-0 bottom-[12%] px-[8%] flex flex-wrap justify-center items-center gap-y-2 text-7xl font-bold leading-tight text-white";

// Per look: word spacing, classes on every word, and the default highlight.
const LOOKS: Record<CaptionLook, { gap: string; word?: string; highlight?: string }> = {
  karaoke: { gap: "gap-x-5", highlight: "text-yellow-300" },
  pop: { gap: "gap-x-5" },
  line: { gap: "gap-x-5" },
  // Every word gets the pill's padding, so the highlight moves without reflowing the line.
  box: { gap: "gap-x-1", word: "px-4 rounded-2xl", highlight: "bg-violet-600" },
  typewriter: { gap: "gap-x-5" },
};

/**
 * Shows the caption page at the current time, one box per word, animated by `look`:
 * - `karaoke`: the current word is highlighted.
 * - `pop`: each word springs up and in as it's spoken.
 * - `line`: the whole page fades and rises in.
 * - `box`: the current word sits on a colored pill.
 * - `typewriter`: letters appear as each word is spoken.
 *
 * Defaults: big bold white text, centered near the bottom with safe margins. `class` overrides
 * them (Tailwind: later classes win; use `gap-x-*` to respace words if you change the size).
 * @example
 * import words from "./voiceover.words.json"
 * <Captions words={words} look="box" class="bottom-[20%] text-6xl" highlightClass="bg-rose-500" />
 */
export function Captions({
  words,
  look = "karaoke",
  highlightClass,
  maxChars,
  maxWords,
  maxGap,
  class: cls,
  className,
  ...rest
}: CaptionsProps): GveElement | null {
  const t = useTime();
  const frame = 1 / useVideo().fps;
  // Same frame tolerance as <Sequence>, so float noise never makes a word a frame late.
  const epsilon = 1e-6 * frame;
  // Every page shows for at least one frame, even if its words have no duration.
  const page = pagesOf(words, { maxChars, maxWords, maxGap }).find(
    ({ start, end }) => t >= start - epsilon && t < Math.max(end, start + frame) - epsilon,
  );
  if (!page) return null;
  const { gap, word: wordClass, highlight: defaultHighlight } = LOOKS[look];
  const highlight = highlightClass ?? defaultHighlight;
  const started = (word: Word): boolean => t >= word.start - epsilon;
  const current = page.words.reduce((last, word, i) => (started(word) ? i : last), -1);
  const entrance = interpolate(t - page.start, [0, 0.25], [0, 1], { extrapolateLeft: "clamp", extrapolateRight: "clamp" });
  const boxes = page.words.map((word, i) => {
    const active = i === current && look !== "line" && look !== "typewriter";
    const props = { class: [wordClass, active ? highlight : undefined].filter(Boolean).join(" ") || undefined };
    switch (look) {
      case "pop": {
        if (!started(word)) return jsx("div", { ...props, style: { opacity: 0 }, children: word.text });
        const s = spring({ t: t - word.start, config: { damping: 12, stiffness: 200 } });
        const opacity = interpolate(t - word.start, [0, 0.08], [0, 1], { extrapolateRight: "clamp" });
        return jsx("div", { ...props, style: { opacity, scale: 0.6 + 0.4 * s, y: (1 - s) * 24 }, children: word.text });
      }
      case "line":
        return jsx("div", { ...props, style: { opacity: entrance, y: (1 - entrance) * 16 }, children: word.text });
      case "typewriter": {
        const letters = graphemes(word.text);
        // What's typed by the end of this frame, so even a word shorter than a frame shows whole.
        const typed = (t - word.start + frame) / Math.max(word.end - word.start, frame);
        const split = started(word) ? Math.min(letters.length, Math.floor(typed * letters.length + 1e-6)) : 0;
        // Unrevealed letters stay in the layout, transparent, so nothing reflows as they appear.
        return jsx("div", {
          ...props,
          children: [letters.slice(0, split).join(""), split < letters.length ? jsx("span", { class: "text-transparent", children: letters.slice(split).join("") }) : null],
        });
      }
      case "karaoke":
      case "box":
        return jsx("div", { ...props, children: word.text });
    }
  });
  return jsx("div", { ...rest, class: [CONTAINER, gap, cls, className].filter(Boolean).join(" "), children: boxes });
}
