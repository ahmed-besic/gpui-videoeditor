import assert from "node:assert/strict";
import { test } from "node:test";

import { tokenize } from "./tokenize.ts";
import type { Lang } from "./tokenize.ts";

/** Non-plain tokens as `type:text`, so cases stay readable. */
const colored = (code: string, lang: Lang): string[] =>
  tokenize(code, lang)
    .filter((t) => t.type !== "plain")
    .map((t) => `${t.type}:${t.text}`);

test("tokenize colors each language's main token kinds", () => {
  const cases: [Lang, string, string[]][] = [
    ["ts", `const total = sum(1.5, "a") // done`, ["keyword:const", "function:sum", "number:1.5", 'string:"a"', "comment:// done"]],
    ["ts", "constant.typeof_x = await load<T>(`x`)", ["keyword:await", "function:load", "string:`x`"]],
    ["json", `{"name": "gve", "n": -2, "ok": true}`, ['property:"name"', 'string:"gve"', 'property:"n"', "number:-2", 'property:"ok"', "keyword:true"]],
    ["bash", `$ npm i -D gve # dev`, ["function:npm", "property:-D", "comment:# dev"]],
    ["bash", `cat "$F" | grep --count x && echo $HOME`, ["function:cat", 'string:"$F"', "function:grep", "property:--count", "function:echo", "keyword:$HOME"]],
  ];
  for (const [lang, code, expected] of cases) assert.deepEqual(colored(code, lang), expected, code);
});

test("tokenize never drops or reorders text, even on unterminated input", () => {
  const sources: [Lang, string][] = [
    ["ts", "/* open comment\nlet s = 'unterminated\n€ 🎉"],
    ["json", '{"a": [1, 2, {"b": "c\\"d"}]'],
    ["bash", "if [ -f x ]; then\n  echo ${A:-b}\nfi"],
  ];
  for (const [lang, code] of sources) {
    assert.equal(
      tokenize(code, lang)
        .map((t) => t.text)
        .join(""),
      code,
    );
  }
});

test("tokenize tells JSX text, regexes, division and nested templates apart", () => {
  const cases: [string, string[]][] = [
    [`return <h1 class="x">It's {t}</h1>`, ["keyword:return", "function:h1", "property:class", 'string:"x"', "function:h1"]],
    [`s.replace(/"/g, "'")`, ["function:replace", 'string:/"/g', `string:"'"`]],
    [String.raw`const re = /https?:\/\//`, ["keyword:const", String.raw`string:/https?:\/\//`]],
    ["`a ${`b ${c}`} d`", ["string:`a ", "string:`b ", "string:`", "string: d`"]],
    ["a / b / c", []],
  ];
  for (const [code, expected] of cases) assert.deepEqual(colored(code, "ts"), expected, code);
});
