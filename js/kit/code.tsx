/** `<CodeBlock>`: a code window with syntax colors and an optional typewriter. */

import { useTime } from "gve";
import type { GveElement } from "gve";
import { cx, NBSP } from "./shared.ts";
import { tokenize } from "./tokenize.ts";
import type { Lang, Token, TokenType } from "./tokenize.ts";

/** Text colors per token type (a dark theme). */
const COLORS: Record<TokenType, string> = {
  plain: "text-slate-200",
  keyword: "text-violet-400",
  string: "text-emerald-300",
  number: "text-amber-300",
  comment: "text-slate-500 italic",
  function: "text-sky-300",
  property: "text-cyan-300",
};

/** What `tokenize` gave, kept: a block's code is the same on every frame. */
const tokenized = new Map<string, Token[]>();

function tokens(code: string, lang: Lang): Token[] {
  const key = `${lang}\n${code}`;
  let found = tokenized.get(key);
  if (!found) {
    if (tokenized.size >= 64) tokenized.clear();
    tokenized.set(key, (found = tokenize(code.replace(/\t/g, "  "), lang)));
  }
  return found;
}

/** Props of `<CodeBlock>`. */
export type CodeBlockProps = {
  code: string;
  /** Default `"ts"`. */
  lang?: Lang;
  /** Shown in the window's title bar, e.g. a file name. */
  title?: string;
  /** Type the code out: `true` at 30 characters per second, or a number of characters per second. */
  typewriter?: boolean | number;
  /** Seconds before typing starts. Default 0. */
  delay?: number;
  /** Number the lines. Default false. */
  lineNumbers?: boolean;
  /** Classes for the window (size, font size, colors). */
  class?: string;
};

/**
 * A dark code window with TS/JS, JSON or bash coloring. With `typewriter`, the code types itself
 * out behind a cursor; untyped text keeps its space, so nothing reflows.
 * @example
 * <CodeBlock title="scene.tsx" code={`const t = useTime()\nreturn <h1>{t}</h1>`} typewriter delay={0.5} />
 */
export function CodeBlock({ code, lang = "ts", title, typewriter = false, delay = 0, lineNumbers = false, class: cls }: CodeBlockProps): GveElement {
  const t = useTime();
  const cps = typewriter === true ? 30 : typewriter || Infinity;
  // Characters typed so far (newlines count, as a short pause).
  let budget = cps === Infinity ? Infinity : Math.max(0, Math.floor((t - delay) * cps + 1e-6));
  type Run = { type: TokenType; text: string; typed: boolean };
  const lines: Run[][] = [[]];
  // Where the typed text ends, while typing.
  let cursor: { line: number; at: number } | undefined;
  for (const token of tokens(code, lang)) {
    token.text.split("\n").forEach((part, i) => {
      if (i > 0) {
        const previous = lines[lines.length - 1]!;
        lines.push([]);
        if (--budget < 0) cursor ??= { line: lines.length - 2, at: previous.length };
      }
      // Spaces don't collapse in code.
      const text = part.replace(/ /g, NBSP);
      const line = lines[lines.length - 1]!;
      const typed = text.slice(0, Math.max(0, budget));
      budget -= text.length;
      if (typed) line.push({ type: token.type, text: typed, typed: true });
      if (typed.length < text.length) {
        cursor ??= { line: lines.length - 1, at: line.length };
        line.push({ type: token.type, text: text.slice(typed.length), typed: false });
      }
    });
  }
  const width = String(lines.length).length;
  const typing = cps !== Infinity;
  return (
    <div class={cx("flex flex-col rounded-2xl bg-[#0d1117] border border-white/10 shadow-2xl font-mono text-3xl", cls)}>
      <div class="flex items-center gap-3 px-6 h-14 rounded-t-2xl bg-white/5">
        <div class="size-4 rounded-full bg-[#ff5f57]" />
        <div class="size-4 rounded-full bg-[#febc2e]" />
        <div class="size-4 rounded-full bg-[#28c840]" />
        {title && <div class="ml-4 font-sans text-xl text-white/50">{title}</div>}
      </div>
      <div class="flex flex-col px-8 py-6 leading-relaxed">
        {lines.map((runs, i) => {
          // Untyped text stays in the layout, transparent, so nothing reflows as it appears. The
          // cursor never takes space: it highlights the next character's cell, or at the end of a
          // line a spare cell that every line keeps while typing.
          const here = cursor?.line === i ? cursor.at : -1;
          const spans = runs.map((run, j) => {
            if (j !== here) return <span class={run.typed ? COLORS[run.type] : "text-transparent"}>{run.text}</span>;
            const [next = "", ...rest] = run.text;
            return [<span class="bg-sky-400 text-transparent">{next}</span>, <span class="text-transparent">{rest.join("")}</span>];
          });
          return (
            <div class="whitespace-nowrap">
              {lineNumbers && <span class="text-white/25">{`${String(i + 1).padStart(width, NBSP)}${NBSP}${NBSP}`}</span>}
              {spans}
              {typing ? <span class={here === runs.length ? "bg-sky-400" : undefined}>{NBSP}</span> : spans.length === 0 && NBSP}
            </div>
          );
        })}
      </div>
    </div>
  );
}
