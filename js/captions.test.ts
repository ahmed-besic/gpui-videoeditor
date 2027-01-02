import assert from "node:assert/strict";
import { test } from "node:test";

import { Captions, cuesToWords, paginate, parseSRT, parseVTT } from "./captions.ts";
import type { CaptionLook, Word } from "./captions.ts";
import { jsx, render } from "./jsx-runtime.ts";
import type { Node } from "./jsx-runtime.ts";

const video = { width: 1920, height: 1080, fps: 30, duration: 10 };
/** The captions box at `t`, if any. */
const captionsAt = (t: number, props: Record<string, unknown>): Node | undefined => {
  const root: Node = JSON.parse(JSON.stringify(render(() => jsx("main", { children: jsx(Captions, props) }), t, video)));
  return typeof root === "string" ? undefined : root.children[0];
};

test("parseSRT handles BOM, CRLF, either millisecond separator, multi-line cues, markup and missing blank lines", () => {
  const srt =
    "\uFEFF1\r\n00:00:01,000 --> 00:00:02,500\r\nHello <i>there</i>\r\n{\\an8}second line\r\n\r\n" +
    "2\r\n00:00:03.25 --> 01:00:04.000 X1:10 X2:20\r\nTom &amp; Jerry\r\n" +
    "3\r\n00:00:05,000 --> 00:00:06,000\r\nno blank line before the number\r\n\r\n\r\n";
  assert.deepEqual(parseSRT(srt), [
    { start: 1, end: 2.5, text: "Hello there\nsecond line" },
    { start: 3.25, end: 3604, text: "Tom & Jerry" },
    { start: 5, end: 6, text: "no blank line before the number" },
  ]);
});

test("parseVTT skips the header, notes, styles, cue ids and settings", () => {
  const vtt = [
    "WEBVTT - Some title",
    "Kind: captions",
    "",
    "NOTE a comment",
    "spanning lines",
    "",
    "STYLE",
    "::cue { color: yellow }",
    "",
    "intro",
    "00:01.000 --> 00:02.000 align:start position:10%",
    "<v Roger>Hi <c.loud>there</c></v>",
    "",
    "00:00:02.000 --> 00:00:03.500",
    "<00:00:02.000>karaoke <00:00:02.500>stamps",
    "",
  ].join("\n");
  assert.deepEqual(parseVTT(vtt), [
    { start: 1, end: 2, text: "Hi there" },
    { start: 2, end: 3.5, text: "karaoke stamps" },
  ]);
});

test("cue markup is stripped, but text that merely contains < and > is kept", () => {
  const cases: [string, string][] = [
    ["if a<b and b>c then", "if a<b and b>c then"],
    ["1 < 2 > 0 <3", "1 < 2 > 0 <3"],
    ["<i>it</i> <B>bold</B> <u>u</u>", "it bold u"],
    ["<c.yellow.bg_blue>hi</c> <v.loud Roger>yo</v> <lang en-GB>hey</lang>", "hi yo hey"],
    ['<font color="#ff0">gold</font>', "gold"],
    ["<00:00:01.000>one <00:01.500>two", "one two"],
    ["{\\an8}top &lt;b&gt;", "top <b>"],
  ];
  for (const [text, expected] of cases) {
    assert.equal(parseSRT(`1\n00:00:01,000 --> 00:00:02,000\n${text}\n`)[0]?.text, expected, text);
  }
});

test("cuesToWords shares each cue's time by character count, ending exactly on the cue's end", () => {
  assert.deepEqual(cuesToWords([{ start: 1.1, end: 2.3, text: "ab\ncdef" }, { start: 3, end: 3, text: "  " }]), [
    { text: "ab", start: 1.1, end: 1.1 + 1.2 / 3 },
    { text: "cdef", start: 1.1 + 1.2 / 3, end: 2.3 },
  ]);
});

const words = (spec: string): Word[] =>
  // "text@start-end text@start-end …"
  spec.split(" ").map((w) => {
    const [text = "", times = ""] = w.split("@");
    const [start = 0, end = 0] = times.split("-").map(Number);
    return { text, start, end };
  });

test("paginate breaks on length, word count and pauses; a page stays up until the next unless there's a pause", () => {
  const input = words("one@0-0.2 two@0.2-0.4 three@0.4-0.6 four@0.6-0.8 five@2-2.2");
  const pages = (options: Parameters<typeof paginate>[1]): [string, number, number][] =>
    paginate(input, options).map((p) => [p.text, p.start, p.end]);
  assert.deepEqual(pages({}), [
    ["one two three four", 0, 0.8],
    ["five", 2, 2.2],
  ]);
  assert.deepEqual(pages({ maxChars: 9 }), [
    ["one two", 0, 0.4],
    ["three", 0.4, 0.6],
    ["four", 0.6, 0.8],
    ["five", 2, 2.2],
  ]);
  assert.deepEqual(pages({ maxWords: 3, maxGap: 2 }), [
    ["one two three", 0, 0.6],
    ["four five", 0.6, 2.2],
  ]);
  assert.deepEqual(paginate([{ text: "  ", start: 0, end: 1 }]), []);
});

test("paginate breaks where a person would, in the fewest pages the limits allow", () => {
  const cases: [string, Parameters<typeof paginate>[1], string[]][] = [
    ["Most people think a good night's sleep starts at bedtime.", { maxChars: 24 }, ["Most people think", "a good night's sleep", "starts at bedtime."]],
    [
      "Morning light resets your body clock, so get outside within an hour of waking.",
      { maxChars: 24 },
      ["Morning light resets", "your body clock,", "so get outside within", "an hour of waking."],
    ],
    // A sentence's end is a better break than a comma, in any language's quotes.
    ["Wait for me, please. Then we can leave together.", { maxChars: 24 }, ["Wait for me, please.", "Then we can", "leave together."]],
    ["„Komm sofort her.“ Dann ging er einfach weg.", { maxWords: 3 }, ["„Komm sofort her.“", "Dann ging er", "einfach weg."]],
    // One short word is never alone if it fits elsewhere, not even after punctuation.
    ["Yes. We go home", { maxChars: 12 }, ["Yes. We", "go home"]],
    ["one two three four", { maxWords: 3 }, ["one two", "three four"]],
    ["an unbelievable story", { maxChars: 8 }, ["an", "unbelievable", "story"]],
  ];
  for (const [text, options, expected] of cases) {
    const input = cuesToWords([{ start: 0, end: 5, text }]);
    assert.deepEqual(paginate(input, options).map((page) => page.text), expected, text);
  }
});

/** The text of each word box, starred if it has the highlight class. */
const boxes = (node: Node | undefined): string[] | undefined =>
  node === undefined || typeof node === "string"
    ? undefined
    : node.children.map((w) => (typeof w === "string" ? w : `${w.children.join("")}${w.props.class === "hi" ? "*" : ""}`));

test("the current word is the last one started, at frame boundaries despite float noise", () => {
  // `of` starts at 0.1 + 0.2 = 0.30000000000000004, which is frame 9 at 30 fps.
  const input = [
    { text: "best", start: 0.1, end: 0.2 },
    { text: "of", start: 0.1 + 0.2, end: 0.5 },
    { text: "all", start: 0.8, end: 1 },
  ];
  const at = (frame: number): string[] | undefined => boxes(captionsAt(frame / video.fps, { words: input, highlightClass: "hi" }));
  const cases: [number, string[] | undefined][] = [
    [2, undefined], // before the first word
    [3, ["best*", "of", "all"]],
    [8, ["best*", "of", "all"]],
    [9, ["best", "of*", "all"]],
    [20, ["best", "of*", "all"]], // a short pause keeps the highlight
    [24, ["best", "of", "all*"]],
    [29, ["best", "of", "all*"]],
    [30, undefined], // the last word has ended
  ];
  for (const [frame, expected] of cases) assert.deepEqual(at(frame), expected, `frame ${frame}`);
});

test("a page whose words have no duration still shows for one frame", () => {
  const input = [
    { text: "hi", start: 1, end: 1.5 },
    { text: "again", start: 3, end: 3 },
  ];
  const cases: [string, number, string[] | undefined][] = [
    ["karaoke", 89, undefined],
    ["karaoke", 90, ["again*"]],
    ["karaoke", 91, undefined],
    // Typewriter shows what's typed by the end of the frame: all of a zero-length word.
    ["typewriter", 90, ["again"]],
  ];
  for (const [look, frame, expected] of cases) {
    assert.deepEqual(boxes(captionsAt(frame / video.fps, { words: input, look, highlightClass: "hi" })), expected, `${look} frame ${frame}`);
  }
});

test("each look animates words without reflowing the page", () => {
  const input = words("hey@1-1.4 there@1.4-2");
  const wordsAt = (look: CaptionLook, t = 1.6): unknown => {
    const tree = captionsAt(t, { words: input, look });
    return typeof tree === "string" ? tree : tree?.children.map((w) => (typeof w === "string" ? w : { ...w.props, children: w.children }));
  };
  assert.deepEqual(wordsAt("karaoke"), [{ children: ["hey"] }, { class: "text-yellow-300", children: ["there"] }]);
  assert.deepEqual(wordsAt("box"), [
    { class: "px-4 rounded-2xl", children: ["hey"] },
    { class: "px-4 rounded-2xl bg-violet-600", children: ["there"] },
  ]);
  // 0.2s into a 0.6s word: 5 letters × 1/3 → 1 shown, the rest transparent but laid out.
  assert.deepEqual(wordsAt("typewriter"), [
    { children: ["hey"] },
    { children: ["t", { type: "span", props: { class: "text-transparent" }, children: ["here"] }] },
  ]);
  // The page fades in as a whole.
  assert.deepEqual(wordsAt("line", 1.125), [
    { style: { opacity: 0.5, y: 8 }, children: ["hey"] },
    { style: { opacity: 0.5, y: 8 }, children: ["there"] },
  ]);
  // Spoken words have popped in; unspoken ones hold their place, invisible.
  assert.partialDeepStrictEqual(wordsAt("pop", 1.3), [{ style: { opacity: 1 } }, { style: { opacity: 0 }, children: ["there"] }]);
});
