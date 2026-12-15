import assert from "node:assert/strict";
import { test } from "node:test";

import { parseCSV, splitChars, splitWords, typewriter } from "./text.ts";

test("typewriter reveals whole characters (code points) by time", () => {
  const cases: [number, string][] = [
    [-1, ""],
    [0, ""],
    [0.1, "H"],
    [0.7 - 0.4, "Hi🎉"], // 0.29999999999999993 still reaches the third character
    [9, "Hi🎉!"],
  ];
  for (const [t, expected] of cases) assert.equal(typewriter("Hi🎉!", t, { cps: 10 }), expected, `t=${t}`);
});

const NBSP = String.fromCharCode(0xa0);

test("splitWords and splitChars return keyed spans styled per piece, keeping spaces visible", () => {
  const plain = (pieces: ReturnType<typeof splitWords>): unknown[] => pieces.map((p) => ({ key: p.key, ...p.props }));
  assert.deepEqual(plain(splitWords("  ship  it\nnow ", (word, i) => ({ class: `w${i}`, id: word }))), [
    { key: 0, class: "w0", id: "ship", children: `ship${NBSP}` },
    { key: 1, class: "w1", id: "it", children: `it${NBSP}` },
    { key: 2, class: "w2", id: "now", children: "now" },
  ]);
  assert.deepEqual(plain(splitChars("a b", (char) => ({ id: char }))), [
    { key: 0, id: "a", children: "a" },
    { key: 1, id: " ", children: NBSP },
    { key: 2, id: "b", children: "b" },
  ]);
});

test("splitChars and typewriter keep user-perceived characters whole", () => {
  const family = "\u{1F468}‍\u{1F469}‍\u{1F467}"; // man ZWJ woman ZWJ girl
  // [name, text, splitChars pieces, typewriter after two characters]
  const cases: [string, string, string[], string][] = [
    ["ZWJ sequence", `a${family}b`, ["a", family, "b"], `a${family}`],
    ["flags pair up", "\u{1F1EF}\u{1F1F5}\u{1F1FA}\u{1F1F8}\u{1F1EB}", ["\u{1F1EF}\u{1F1F5}", "\u{1F1FA}\u{1F1F8}", "\u{1F1EB}"], "\u{1F1EF}\u{1F1F5}\u{1F1FA}\u{1F1F8}"],
    ["combining marks", "ẹ́xy", ["ẹ́", "x", "y"], "ẹ́x"],
    ["variation selectors and keycaps", "❤️1️⃣☺︎", ["❤️", "1️⃣", "☺︎"], "❤️1️⃣"],
    ["skin tones", "\u{1F44B}\u{1F3FD}\u{1F44D}\u{1F44D}", ["\u{1F44B}\u{1F3FD}", "\u{1F44D}", "\u{1F44D}"], "\u{1F44B}\u{1F3FD}\u{1F44D}"],
    ["CRLF is one break", "a\r\nb", ["a", NBSP, "b"], "a\r\n"],
  ];
  for (const [name, text, pieces, typed] of cases) {
    assert.deepEqual(splitChars(text).map((piece) => piece.props.children), pieces, name);
    assert.equal(typewriter(text, 2, { cps: 1 }), typed, `typewriter: ${name}`);
  }
});

test("parseCSV follows RFC 4180: quotes, escaped quotes, line breaks in fields, CRLF, BOM", () => {
  const csv = '﻿name,quote,n\r\n"Smith, J","He said ""hi""\nthen left",007\r\n\r\nLee,,-1.5e3\nshort';
  assert.deepEqual(parseCSV(csv), [
    { name: "Smith, J", quote: 'He said "hi"\nthen left', n: "007" },
    { name: "Lee", quote: "", n: "-1.5e3" },
    { name: "short", quote: "", n: "" },
  ]);
  assert.deepEqual(parseCSV(""), []);
  // A quoted empty field is a record; a blank line isn't.
  assert.deepEqual(parseCSV('a\n""\n\nx'), [{ a: "" }, { a: "x" }]);
  assert.throws(() => parseCSV('a\n"open'), /never closed/);
});

test("parseCSV with numbers converts only unquoted numbers without a leading zero", () => {
  const cases: [string, string | number][] = [
    ["1", 1],
    [" 2 ", 2],
    ["0", 0],
    ["0.5", 0.5],
    ["-1.5e3", -1500],
    [".5", 0.5],
    ["007", "007"],
    ["00", "00"],
    ["-01", "-01"],
    ['"42"', "42"],
    ["x", "x"],
    ["", ""],
  ];
  for (const [field, expected] of cases) {
    assert.deepEqual(parseCSV(`v,end\n${field},.`, { numbers: true }), [{ v: expected, end: "." }], field);
  }
});
