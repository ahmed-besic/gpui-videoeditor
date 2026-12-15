/** A tiny syntax tokenizer for `<CodeBlock>`: enough to color TS/JS, JSON and bash. Pure, no imports. */

/** Languages `tokenize` knows. */
export type Lang = "ts" | "js" | "json" | "bash";

/** What a token is, for coloring. Bash: commands are `function`, flags `property`, `$VARS` `keyword`. */
export type TokenType = "plain" | "keyword" | "string" | "number" | "comment" | "function" | "property";

/** A run of source text. Concatenating every token's `text` gives back the source. */
export type Token = { type: TokenType; text: string };

type Rule = readonly [TokenType, RegExp];

const STRINGS = String.raw`"(?:\\.|[^"\\\n])*"?|'(?:\\.|[^'\\\n])*'?`;

const TS_KEYWORDS =
  "abstract as async await break case catch class const continue declare default delete do else enum export extends false finally for from function if implements import in instanceof interface keyof let new null of private protected public readonly return satisfies static super switch this throw true try type typeof undefined var void while yield";

const word = (words: string): string => String.raw`\b(?:${words.split(" ").join("|")})\b`;

// Tried in order at each position; the first match wins. Identifiers are matched whole, so a
// keyword inside a longer name stays plain. Comments, regexes, templates and JSX are handled by
// `script`, which knows the context.
const TS: readonly Rule[] = [
  ["string", new RegExp(STRINGS, "y")],
  ["number", /\b(?:0[xob][\da-f_]+|\d[\d_]*(?:\.\d+)?(?:e[+-]?\d+)?)n?\b/iy],
  ["keyword", new RegExp(word(TS_KEYWORDS), "y")],
  ["function", /[A-Za-z_$][\w$]*(?=\s*(?:<[\w\s,<>[\]]*>\s*)?\()/y],
  ["plain", /[A-Za-z_$][\w$]*/y],
];

const JSON_RULES: readonly Rule[] = [
  ["property", /"(?:\\.|[^"\\\n])*"(?=\s*:)/y],
  ["string", new RegExp(STRINGS, "y")],
  ["number", /-?\d+(?:\.\d+)?(?:e[+-]?\d+)?/iy],
  ["keyword", /\b(?:true|false|null)\b/y],
];

const BASH_KEYWORDS = "if then else elif fi for in do done while until case esac function return export local";

const BASH: readonly Rule[] = [
  ["comment", /#[^\n]*/y],
  ["string", new RegExp(STRINGS, "y")],
  ["keyword", /\$\{[^}\n]*\}?|\$[A-Za-z_]\w*|\$[0-9@#?*!$-]/y],
  ["property", /--?[A-Za-z][\w-]*(?:=\S*)?/y],
  ["number", /\b\d+(?:\.\d+)?\b/y],
  ["keyword", new RegExp(word(BASH_KEYWORDS), "y")],
  // A word: a command if it starts a command (see `tokenize`), else plain.
  ["plain", /[^\s|&;()<>'"$#]+/y],
];

const RULES: Record<"json" | "bash", readonly Rule[]> = { json: JSON_RULES, bash: BASH };

/** Appends `text`, merging it into the previous token when the type matches. */
function push(out: Token[], type: TokenType, text: string): void {
  const last = out[out.length - 1];
  if (last && last.type === type) last.text += text;
  else out.push({ type, text });
}

/**
 * Splits `code` into colored runs. Unknown syntax stays `plain`; nothing is ever dropped.
 * @example tokenize("const x = 1", "ts") // keyword "const", plain " x = ", number "1"
 */
export function tokenize(code: string, lang: Lang): Token[] {
  if (lang === "ts" || lang === "js") return script(code);
  const rules = RULES[lang];
  const out: Token[] = [];
  // Bash: the next word is a command at the start of a line, after | & ; ( and after `if`, `then`, `do`, ….
  let command = true;
  let i = 0;
  while (i < code.length) {
    let matched = false;
    for (const [type, regex] of rules) {
      regex.lastIndex = i;
      const text = regex.exec(code)?.[0];
      if (!text) continue;
      let kind = type;
      if (lang === "bash") {
        if (type === "plain" && command) kind = "function";
        command = type === "keyword" && /^(?:if|then|else|elif|do|while|until)$/.test(text);
      }
      push(out, kind, text);
      i += text.length;
      matched = true;
      break;
    }
    if (matched) continue;
    const char = code[i]!;
    if (lang === "bash") {
      if (/[|&;(\n]/.test(char)) command = true;
      // The `$ ` of a shell prompt doesn't start an argument.
      else if (!/\s/.test(char) && !(char === "$" && command)) command = false;
    }
    push(out, "plain", char);
    i++;
  }
  return out;
}

const COMMENT = /\/\/[^\n]*|\/\*[\s\S]*?(?:\*\/|$)/y;
// A regex literal; it can't start with `/` or `*` (that's a comment).
const REGEX = /\/(?![*/])(?:\\.|\[(?:\\.|[^\]\\\n])*\]|[^/\\\n[])+\/[a-z]*/y;
const TEMPLATE_TEXT = /(?:\\[\s\S]|\$(?!\{)|[^`\\$])+/y;
const TAG_NAME = /[\w.:-]*/y;
// After these (or at the start), `/` starts a regex and `<` a JSX element, not division or less-than.
const EXPRESSION_START = /^(?:[(,=:[!&|?{};>+\-*%~^]|return|typeof|case|do|else|in|of|yield|await|void|delete|new|)$/;

/**
 * TS/JS with context: a mode stack for code, `{…}` inside templates and JSX, template text, JSX
 * tags and JSX text (where quotes are just text). `prev` is the last significant code token.
 */
function script(code: string): Token[] {
  const out: Token[] = [];
  const stack: ("code" | "template" | "tag" | "text")[] = ["code"];
  let prev = "";
  let i = 0;
  const emit = (type: TokenType, text: string): void => {
    push(out, type, text);
    i += text.length;
  };
  const at = (regex: RegExp): string | undefined => {
    regex.lastIndex = i;
    return regex.exec(code)?.[0] || undefined;
  };
  const openTag = (): void => {
    emit("plain", "<");
    const name = at(TAG_NAME);
    if (name) emit("function", name);
    stack.push("tag");
  };
  while (i < code.length) {
    const mode = stack[stack.length - 1];
    const c = code[i]!;
    if (mode === "template") {
      const text = at(TEMPLATE_TEXT);
      if (text) emit("string", text);
      else if (code.startsWith("${", i)) {
        emit("plain", "${");
        stack.push("code");
        prev = "{";
      } else {
        emit("string", "`");
        stack.pop();
        prev = ")";
      }
      continue;
    }
    if (mode === "text") {
      const text = at(/[^<{]+/y);
      if (text) emit("plain", text);
      else if (c === "{") {
        emit("plain", "{");
        stack.push("code");
        prev = "{";
      } else if (code.startsWith("</", i)) {
        emit("plain", "</");
        const name = at(TAG_NAME);
        if (name) emit("function", name);
        stack.pop();
        prev = ")";
      } else openTag();
      continue;
    }
    if (mode === "tag") {
      if (code.startsWith("/>", i)) {
        emit("plain", "/>");
        stack.pop();
        prev = ")";
      } else if (c === ">") {
        emit("plain", ">");
        stack[stack.length - 1] = "text";
      } else if (c === "{") {
        emit("plain", "{");
        stack.push("code");
        prev = "{";
      } else {
        const string = at(new RegExp(STRINGS, "y"));
        const name = at(/[A-Za-z_$][\w$:.-]*/y);
        if (string) emit("string", string);
        else if (name) emit("property", name);
        else emit("plain", c);
      }
      continue;
    }
    const space = at(/\s+/y);
    if (space) {
      emit("plain", space);
      continue;
    }
    const comment = at(COMMENT);
    if (comment) {
      emit("comment", comment);
      continue;
    }
    const expression = EXPRESSION_START.test(prev);
    const regex = c === "/" && expression ? at(REGEX) : undefined;
    if (regex) {
      emit("string", regex);
      prev = ")";
      continue;
    }
    if (c === "<" && expression && /[A-Za-z>]/.test(code[i + 1] ?? "")) {
      openTag();
      continue;
    }
    if (c === "`") {
      emit("string", "`");
      stack.push("template");
      continue;
    }
    if (c === "{" || c === "}") {
      emit("plain", c);
      // A `}` closing a template's or JSX's `{…}` returns to that mode.
      if (c === "{") stack.push("code");
      else if (stack.length > 1) stack.pop();
      prev = c;
      continue;
    }
    let matched = false;
    for (const [type, regex] of TS) {
      regex.lastIndex = i;
      const text = regex.exec(code)?.[0];
      if (!text) continue;
      emit(type, text);
      prev = type === "keyword" ? text : text.slice(-1);
      matched = true;
      break;
    }
    if (matched) continue;
    emit("plain", c);
    prev = c;
  }
  return out;
}
