/**
 * GVE's JSX runtime. `jsx()` only describes elements; nothing runs until the
 * frame is resolved top-down, so components read time from context
 * (`useTime()`) and `<Sequence>` can shift time for its subtree.
 */

/** Anything JSX accepts as a child. Booleans, `null` and `undefined` render nothing. */
export type Child = GveElement | string | number | boolean | null | undefined | readonly Child[];

/** Props as the runtime sees them. TypeScript checks the real props at each JSX site. */
export type Props = { readonly [key: string]: unknown };

/**
 * Inline styles with camelCase CSS-like keys. Numbers are px (degrees for `rotate`). Overrides `class`.
 * @example <div style={{ opacity: 0.5, x: 120, rotate: 45, backgroundColor: "#0b0b0d" }} />
 */
export type Style = { readonly [property: string]: string | number };

/** Props every element accepts. `class` takes Tailwind classes; `className` is an alias. */
export type CommonProps = { class?: string; className?: string; style?: Style; id?: string; children?: Child };

/** A function component: props in, children out. */
// The method-signature trick makes the parameter bivariant, so components with
// specific props types fit one signature without `any`.
export type Component = { bivarianceHack(props: Props): Child }["bivarianceHack"];

/** @internal A place in the scene's code, as compiled JSX gives it. */
type Source = { fileName: string; lineNumber: number; columnNumber: number };

/** A JSX element: a lazy description that renders when the frame is resolved. */
export class GveElement {
  readonly type: string | Component;
  readonly props: Props;
  readonly key: string | number | undefined;
  /** @internal Where its JSX is; only `jsxDEV` knows. */
  declare source: Source | undefined;
  constructor(type: string | Component, props: Props, key?: string | number) {
    this.type = type;
    this.props = props;
    this.key = key;
  }
}

/** Creates an element. Called by compiled JSX; you rarely call it yourself. */
export function jsx(type: string | Component, props: Props, key?: string | number): GveElement {
  return new GveElement(type, props, key);
}

/** Same as `jsx`, for elements with several static children. */
export const jsxs: typeof jsx = jsx;

/** @internal `jsx` for `gve check` and `gve inspect`, whose JSX compiles to calls that say where it is. */
export function jsxDEV(type: string | Component, props: Props, key: string | number | undefined, _static: boolean, source: Source): GveElement {
  const element = new GveElement(type, props, key);
  element.source = source;
  return element;
}

/**
 * Classic element factory. Compiled JSX uses it when `key` follows a spread.
 * @example items.map((p) => <Card {...p} key={p.id} />)
 */
export function createElement(type: string | Component, config: Props | null, ...children: unknown[]): GveElement {
  // `__source` and `__self` come with `jsxDEV`.
  const { key, __source, __self, ...rest } = config ?? {};
  const props: Record<string, unknown> = rest;
  if (children.length > 0) props.children = children.length === 1 ? children[0] : children;
  const element = new GveElement(type, props, typeof key === "string" || typeof key === "number" ? key : undefined);
  if (__source) element.source = __source as Source;
  return element;
}

/**
 * Groups children without a wrapper element.
 * @example <><h1>Title</h1><p>Body</p></>
 */
export function Fragment(props: { children?: Child }): Child {
  return props.children;
}

/** The video's fixed settings, from the scene's `meta` export. */
export type VideoInfo = { width: number; height: number; fps: number; duration: number };

type Scope = {
  /** Local time in seconds. */
  t: number;
  /**
   * Local time of the output frame: `t` at the shutter's opening. With motion blur a frame is
   * drawn at several `t`s, but what's active (sequences, loops, transitions) follows the frame,
   * so cuts stay hard. Without motion blur it's `t`.
   */
  frameT: number;
  /** Absolute time, in seconds, where local time is 0. */
  start: number;
  /** Absolute end of the enclosing sequence's window, in seconds. */
  end: number;
  /** Sequence path, for stable audio keys. */
  path: string;
  video: VideoInfo;
};

let scope: Scope | undefined;

/** Where the innermost element being resolved that knows its place is. */
let site: Source | undefined;

/** @internal The time scope of the component being rendered. */
export function currentScope(hook: string): Scope {
  if (!scope) throw new Error(`${hook} can only be called while a frame renders, inside a component`);
  return scope;
}

/**
 * Seconds since the start of the enclosing `<Sequence>` (or of the video).
 * @example
 * const t = useTime()
 * return <div style={{ opacity: interpolate(t, [0, 0.5], [0, 1]) }} />
 */
export function useTime(): number {
  return currentScope("useTime()").t;
}

/**
 * Whole frames since the start of the enclosing `<Sequence>`. Prefer `useTime()`: GVE works in seconds.
 * @example const frame = useFrame() // 0, 1, 2, ... at 30 fps
 */
export function useFrame(): number {
  const { frameT, video } = currentScope("useFrame()");
  return Math.floor(frameT * video.fps + 1e-6);
}

/**
 * The video's `width`, `height`, `fps` and `duration` (seconds).
 * @example const { width, height } = useVideo()
 */
export function useVideo(): VideoInfo {
  return currentScope("useVideo()").video;
}

function stateless(hook: string): never {
  throw new Error(
    `${hook} isn't available: GVE scenes are pure functions of time. Derive values from useTime() instead of storing them.`,
  );
}

/** Not supported: GVE scenes are pure functions of time. Derive state from `useTime()`. */
export function useState(): never {
  return stateless("useState");
}

/** Not supported: GVE scenes are pure functions of time. Nothing runs between frames. */
export function useEffect(): never {
  return stateless("useEffect");
}

/** Not supported: GVE scenes are pure functions of time. Nothing persists between frames. */
export function useRef(): never {
  return stateless("useRef");
}

function Shift(): never {
  throw new Error("unreachable: shifted subtrees are resolved, never called");
}

/** A subtree rendered in another time scope (see `shift`). */
class Shifted extends GveElement {
  readonly scope: Scope;
  constructor(scope: Scope, children: unknown) {
    super(Shift, { children });
    this.scope = scope;
  }
}

/** @internal Renders `children` (or `children(t)`) in time scope `next`. */
export function shift(next: Scope, children: unknown): GveElement {
  return new Shifted(next, children);
}

function within<T>(element: Shifted, render: (children: unknown) => T): T {
  const outer = scope;
  scope = element.scope;
  try {
    const children = element.props.children;
    return render(typeof children === "function" ? children(element.scope.t) : children);
  } finally {
    scope = outer;
  }
}

/** A node of the plain-data tree handed to Rust. */
export type Node = string | { type: string; props: Record<string, unknown>; children: Node[]; source?: string };

const BLOCK = new Set(
  "div p h1 h2 h3 h4 h5 h6 section main header footer article aside nav ul ol li button figure figcaption blockquote pre label form table thead tbody tfoot tr td th dl dt dd hr".split(
    " ",
  ),
);
// Inline tags and their Tailwind-preflight defaults.
const INLINE: Record<string, string> = {
  span: "",
  a: "",
  b: "font-bold",
  strong: "font-bold",
  em: "italic",
  i: "italic",
  code: "font-mono",
};

function joinClass(a: unknown, b?: unknown, c?: unknown): string | undefined {
  let out = typeof a === "string" && a !== "" ? a : "";
  if (typeof b === "string" && b !== "") out = out === "" ? b : `${out} ${b}`;
  if (typeof c === "string" && c !== "") out = out === "" ? c : `${out} ${c}`;
  return out === "" ? undefined : out;
}

/** Common props, with `className` folded into `class`. */
function commonProps(props: Props, defaultClass?: string): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const key in props) {
    if (key === "children" || key === "class" || key === "className") continue;
    out[key] = props[key];
  }
  const cls = joinClass(defaultClass, props.class, props.className);
  if (cls !== undefined) out.class = cls;
  return out;
}

function pushText(out: Node[], text: string): void {
  const last = out[out.length - 1];
  if (typeof last === "string") out[out.length - 1] = last + text;
  else out.push(text);
}

function resolveInto(child: unknown, out: Node[]): void {
  if (child == null || typeof child === "boolean") return;
  if (typeof child === "string") return pushText(out, child);
  if (typeof child === "number") return pushText(out, String(child));
  if (Array.isArray(child)) {
    for (const c of child) resolveInto(c, out);
    return;
  }
  if (!(child instanceof GveElement)) {
    throw new TypeError(`Objects aren't valid JSX children (got ${JSON.stringify(child)})`);
  }
  if (child instanceof Shifted) return within(child, (children) => resolveInto(children, out));
  const { type, props } = child;
  // What a library component (or `splitWords`) makes has no place of its own: it's where the
  // scene uses it.
  const outer = site;
  site = child.source ?? outer;
  if (typeof type === "function") resolveInto(type(props), out);
  else {
    const node = intrinsic(type, props, child.key);
    if (site) node.source = `${site.fileName}:${site.lineNumber}:${site.columnNumber}`;
    out.push(node);
  }
  site = outer;
}

const EMPTY_CHILDREN: Node[] = [];

function resolveChildren(children: unknown): Node[] {
  if (children == null || typeof children === "boolean") return EMPTY_CHILDREN;
  if (typeof children === "string") return [children];
  if (typeof children === "number") return [String(children)];
  const out: Node[] = [];
  resolveInto(children, out);
  return out;
}

function intrinsic(tag: string, props: Props, key: string | number | undefined): Exclude<Node, string> {
  if (tag === "div" || tag === "sequence" || BLOCK.has(tag)) {
    return { type: tag === "sequence" ? tag : "div", props: commonProps(props), children: resolveChildren(props.children) };
  }
  const inline = INLINE[tag];
  if (inline !== undefined) {
    return { type: "span", props: commonProps(props, inline), children: resolveChildren(props.children) };
  }
  switch (tag) {
    case "img":
      return { type: "img", props: commonProps(props), children: EMPTY_CHILDREN };
    case "svg": {
      const { class: cls, className, style, id, ...attrs } = props;
      let markup = svgElement("svg", { xmlns: "http://www.w3.org/2000/svg", ...attrs });
      if (markup.includes(" xlink:")) markup = markup.replace("<svg", '<svg xmlns:xlink="http://www.w3.org/1999/xlink"');
      return { type: "svg", props: { markup, class: joinClass(cls, className), style, id }, children: EMPTY_CHILDREN };
    }
    case "video": {
      const { src, trimStart = 0, playbackRate = 1, volume = 1, muted = false, ...rest } = props;
      const { t, path } = currentScope("<video>");
      const time = Number(trimStart) + t * Number(playbackRate);
      const id = mediaKey(path, src, key);
      return { type: "video", props: { ...commonProps(rest), src, time, rate: playbackRate, volume, muted, key: id }, children: EMPTY_CHILDREN };
    }
    case "audio": {
      const { src, trimStart = 0, playbackRate = 1, volume = 1, ...rest } = props;
      const { t, path } = currentScope("<audio>");
      const time = Number(trimStart) + t * Number(playbackRate);
      const id = mediaKey(path, src, key);
      return { type: "audio", props: { ...commonProps(rest), src, time, rate: playbackRate, volume, key: id }, children: EMPTY_CHILDREN };
    }
    default:
      throw new Error(`<${tag}> isn't supported. Use div (or any block tag), span, b, i, code, img, svg, video or audio.`);
  }
}

/** A media track's identity across frames: sequence path, `src` and the JSX key, so the mixer can stitch it. */
const mediaKey = (path: string, src: unknown, key: string | number | undefined): string =>
  `${path}/${String(src)}${key === undefined ? "" : `#${key}`}`;

// SVG attributes that keep their camelCase spelling; every other camelCase prop becomes kebab-case.
const CAMEL_SVG_ATTRS = new Set(
  "viewBox preserveAspectRatio gradientUnits gradientTransform patternUnits patternContentUnits patternTransform clipPathUnits maskUnits maskContentUnits filterUnits primitiveUnits markerUnits markerWidth markerHeight refX refY pathLength stdDeviation textLength lengthAdjust spreadMethod startOffset baseFrequency numOctaves stitchTiles tableValues kernelMatrix kernelUnitLength diffuseConstant specularConstant specularExponent surfaceScale edgeMode targetX targetY xChannelSelector yChannelSelector".split(
    " ",
  ),
);

// Every attribute of every SVG element passes through here on each (sub)frame, and regex replaces
// are slow in QuickJS: names are converted once, values replaced only when they need it.
const svgAttrNames = new Map([
  ["className", "class"],
  ["xlinkHref", "xlink:href"],
  ["xmlnsXlink", "xmlns:xlink"],
]);

function svgAttrName(name: string): string {
  let attr = svgAttrNames.get(name);
  if (attr === undefined) {
    attr = CAMEL_SVG_ATTRS.has(name) ? name : name.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`);
    svgAttrNames.set(name, attr);
  }
  return attr;
}

// `includes` scans a long path ten times faster than a regex does in QuickJS.
const escapeText = (s: string): string =>
  s.includes("&") || s.includes("<") || s.includes(">")
    ? s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")
    : s;
const escapeAttr = (s: string): string => {
  const text = escapeText(s);
  return text.includes('"') ? text.replace(/"/g, "&quot;") : text;
};

function svgStyle(style: unknown): string {
  if (typeof style !== "object" || style === null) return String(style);
  return Object.entries(style)
    .map(([k, v]) => `${svgAttrName(k)}:${String(v)}`)
    .join(";");
}

function svgElement(tag: string, props: Props): string {
  let attrs = "";
  for (const name of Object.keys(props)) {
    const value = props[name];
    if (name === "children" || value == null || value === false) continue;
    const text = name === "style" ? svgStyle(value) : String(value);
    attrs += ` ${svgAttrName(name)}="${escapeAttr(text)}"`;
  }
  const inner = svgMarkup(props.children);
  return inner === "" ? `<${tag}${attrs}/>` : `<${tag}${attrs}>${inner}</${tag}>`;
}

function svgMarkup(child: unknown): string {
  if (child == null || typeof child === "boolean") return "";
  if (typeof child === "string") return escapeText(child);
  if (typeof child === "number") return String(child);
  if (Array.isArray(child)) return child.map(svgMarkup).join("");
  if (!(child instanceof GveElement)) {
    throw new TypeError(`Objects aren't valid SVG children (got ${JSON.stringify(child)})`);
  }
  // Components resolve in their time scope, as outside SVG; sequences contribute only their content.
  if (child instanceof Shifted) return within(child, svgMarkup);
  const { type, props } = child;
  if (typeof type === "function") return svgMarkup(type(props));
  if (type === "sequence") return svgMarkup(props.children);
  return svgElement(type, props);
}

/**
 * @internal Resolves one frame: renders `component` at time `t` into the plain node tree.
 * A component that returns several nodes (or none) is wrapped in a `div`. With motion blur, `t`
 * is a subframe's time and `frameT` the output frame's (see `Scope.frameT`).
 */
export function render(component: Component, t: number, video: VideoInfo, frameT = t): Node {
  const outer = scope;
  scope = { t, frameT, start: 0, end: video.duration, path: "", video };
  site = undefined;
  try {
    const { fps, width, height } = video;
    const frame = Math.floor(frameT * fps + 1e-6);
    const out = resolveChildren(new GveElement(component, { t, frame, fps, width, height }));
    const [only] = out;
    return out.length === 1 && only !== undefined && typeof only !== "string"
      ? only
      : { type: "div", props: {}, children: out };
  } finally {
    scope = outer;
  }
}

// `key` is accepted on every JSX element (it names audio tracks; see `<audio>`).
type Keyed = { key?: string | number };
type Tag = CommonProps & Keyed;
type NoChildren = Omit<CommonProps, "children"> & Keyed;
type Media = NoChildren & {
  /** Project-relative path to the media file. */
  src: string;
  /** Seconds to skip at the start of the file. Default 0. */
  trimStart?: number;
  /** Playback speed. Default 1. */
  playbackRate?: number;
  /** 0 to 1. Default 1. Compute it from time for fades and ducking. */
  volume?: number;
};
/** SVG elements take SVG attributes, in React camelCase (`strokeWidth`) or as written (`viewBox`). */
type SvgProps = Tag & { readonly [attribute: string]: unknown };

/** TSX typing for GVE scenes. */
export declare namespace JSX {
  type Element = GveElement;
  type ElementType = string | ((props: never) => Child);
  interface ElementChildrenAttribute {
    children: {};
  }
  interface IntrinsicAttributes {
    key?: string | number;
  }
  interface IntrinsicElements {
    // Block tags render as `div`.
    div: Tag;
    p: Tag;
    h1: Tag;
    h2: Tag;
    h3: Tag;
    h4: Tag;
    h5: Tag;
    h6: Tag;
    section: Tag;
    main: Tag;
    header: Tag;
    footer: Tag;
    article: Tag;
    aside: Tag;
    nav: Tag;
    ul: Tag;
    ol: Tag;
    li: Tag;
    button: Tag;
    figure: Tag;
    figcaption: Tag;
    blockquote: Tag;
    pre: Tag;
    label: Tag;
    form: Tag;
    table: Tag;
    thead: Tag;
    tbody: Tag;
    tfoot: Tag;
    tr: Tag;
    td: Tag;
    th: Tag;
    dl: Tag;
    dt: Tag;
    dd: Tag;
    hr: Tag;
    // Inline text runs render as `span` (`b`/`strong` bold, `em`/`i` italic, `code` mono).
    span: Tag;
    a: Tag;
    b: Tag;
    strong: Tag;
    em: Tag;
    i: Tag;
    code: Tag;
    /** An image: PNG, JPG, WebP, GIF or SVG file. */
    img: NoChildren & { src: string };
    /** A video clip. Its frame follows local time: `trimStart + t * playbackRate`. */
    video: Media & { muted?: boolean };
    /** An audio track, audible while its sequence is active. Not drawn. */
    audio: Media;
    /** Inline SVG, rasterized as a whole. `class`/`style` size the box; the rest is SVG markup. */
    svg: SvgProps;
    // Elements inside <svg>.
    g: SvgProps;
    defs: SvgProps;
    path: SvgProps;
    circle: SvgProps;
    ellipse: SvgProps;
    rect: SvgProps;
    line: SvgProps;
    polyline: SvgProps;
    polygon: SvgProps;
    text: SvgProps;
    tspan: SvgProps;
    textPath: SvgProps;
    linearGradient: SvgProps;
    radialGradient: SvgProps;
    stop: SvgProps;
    clipPath: SvgProps;
    mask: SvgProps;
    pattern: SvgProps;
    use: SvgProps;
    symbol: SvgProps;
    marker: SvgProps;
    image: SvgProps;
    filter: SvgProps;
    feGaussianBlur: SvgProps;
    feOffset: SvgProps;
    feBlend: SvgProps;
    feColorMatrix: SvgProps;
    feFlood: SvgProps;
    feComposite: SvgProps;
    feMerge: SvgProps;
    feMergeNode: SvgProps;
    feDropShadow: SvgProps;
  }
}
