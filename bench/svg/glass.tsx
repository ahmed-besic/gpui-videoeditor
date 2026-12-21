// The SVG bench's picture (#81), shared by its two variants: glass panels with moving
// highlights, overlapping opaque faces, clipped gradients and a logo reveal. Synthetic geometry,
// no media. Each shape is drawn at a given origin, so transformed.tsx draws it once at 0,0 and
// moves it with CSS transforms, and rewritten.tsx writes it at its position into one SVG every
// frame.

export const meta = { width: 1280, height: 720, fps: 30, duration: 3 };

/** Panel corner radius, and the width of a panel's highlight band. */
export const R = 28;
export const BAND = 120;

export const PANELS = [
  { x: 140, y: 110, w: 560, h: 340, dx: 24, dy: 14, phase: 0 },
  { x: 640, y: 70, w: 460, h: 280, dx: -20, dy: 18, phase: 0.35 },
  { x: 520, y: 360, w: 540, h: 290, dx: 18, dy: -12, phase: 0.7 },
];

/** Opaque faces over the panels, overlapping each other; `spin` is degrees per second. */
export const FACES = [
  { x: 470, y: 455, r: 125, sides: 6, fill: "#f59e0b", inner: "#b45309", spin: 24 },
  { x: 650, y: 360, r: 120, sides: 4, fill: "#0ea5e9", inner: "#075985", spin: -18 },
];

export const LOGO = { x: 96, y: 580, w: 300, h: 110 };

const TAU = 2 * Math.PI;
const loop = (t: number, phase: number) => t / meta.duration + phase;

export function panelAt(i: number, t: number) {
  const p = PANELS[i];
  const a = TAU * loop(t, p.phase);
  return { x: p.x + p.dx * Math.sin(a), y: p.y + p.dy * Math.cos(a) };
}

/** The highlight band's left edge in its panel, sweeping left to right. */
export function bandAt(i: number, t: number) {
  const p = PANELS[i];
  return -BAND + (p.w + BAND) * (loop(t, p.phase) % 1);
}

export function faceAt(i: number, t: number) {
  const f = FACES[i];
  const a = TAU * loop(t, i / 2);
  return { x: f.x + 30 * Math.sin(a), y: f.y + 16 * Math.cos(a), angle: f.spin * t };
}

/** How much of the logo is revealed, left to right, from 0.4 s to 2 s. At 1.4 s (the golden
 * frames in crates/gve/tests/golden.rs) it's 205 px, through the middle bar. */
export function revealAt(t: number) {
  const k = Math.min(1, Math.max(0, (t - 0.4) / 1.6));
  return LOGO.w * k * k * (3 - 2 * k);
}

const n = (v: number) => v.toFixed(2);

function rounded(x: number, y: number, w: number, h: number, r: number) {
  return [
    `M ${n(x + r)} ${n(y)} H ${n(x + w - r)} A ${r} ${r} 0 0 1 ${n(x + w)} ${n(y + r)}`,
    `V ${n(y + h - r)} A ${r} ${r} 0 0 1 ${n(x + w - r)} ${n(y + h)}`,
    `H ${n(x + r)} A ${r} ${r} 0 0 1 ${n(x)} ${n(y + h - r)}`,
    `V ${n(y + r)} A ${r} ${r} 0 0 1 ${n(x + r)} ${n(y)} Z`,
  ].join(" ");
}

function polygon(x: number, y: number, r: number, sides: number, degrees: number) {
  const points = Array.from({ length: sides }, (_, k) => {
    const a = ((degrees + (360 * k) / sides) * Math.PI) / 180;
    return `${k === 0 ? "M" : "L"} ${n(x + r * Math.cos(a))} ${n(y + r * Math.sin(a))}`;
  });
  return `${points.join(" ")} Z`;
}

export function Background() {
  return (
    <g>
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0" stopColor="#0b1026" />
          <stop offset="1" stopColor="#1e1b4b" />
        </linearGradient>
        <radialGradient id="blobA">
          <stop offset="0" stopColor="#6366f1" stopOpacity="0.55" />
          <stop offset="1" stopColor="#6366f1" stopOpacity="0" />
        </radialGradient>
        <radialGradient id="blobB">
          <stop offset="0" stopColor="#ec4899" stopOpacity="0.45" />
          <stop offset="1" stopColor="#ec4899" stopOpacity="0" />
        </radialGradient>
      </defs>
      <rect width={meta.width} height={meta.height} fill="url(#bg)" />
      <circle cx="300" cy="170" r="340" fill="url(#blobA)" />
      <circle cx="1060" cy="580" r="400" fill="url(#blobB)" />
    </g>
  );
}

/** Panel `i`'s translucent body at x, y, with a sheen clipped to its rounded corners. Defines
 * the clip `#body{i}`, which rewritten.tsx also clips the highlight band with. */
export function PanelBody({ i, x, y }: { i: number; x: number; y: number }) {
  const { w, h } = PANELS[i];
  return (
    <g>
      <defs>
        <linearGradient id={`glass${i}`} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="#ffffff" stopOpacity="0.22" />
          <stop offset="1" stopColor="#ffffff" stopOpacity="0.05" />
        </linearGradient>
        <linearGradient id={`sheen${i}`} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0.4" stopColor="#ffffff" stopOpacity="0.35" />
          <stop offset="1" stopColor="#ffffff" stopOpacity="0" />
        </linearGradient>
        <clipPath id={`body${i}`}>
          <path d={rounded(x, y, w, h, R)} />
        </clipPath>
      </defs>
      {/* The stroke sits inside the box, so a box-sized SVG doesn't cut it. */}
      <path
        d={rounded(x + 0.75, y + 0.75, w - 1.5, h - 1.5, R - 0.75)}
        fill={`url(#glass${i})`}
        stroke="#ffffff"
        strokeOpacity="0.4"
        strokeWidth="1.5"
      />
      <ellipse
        clipPath={`url(#body${i})`}
        cx={n(x + w * 0.35)}
        cy={n(y - h * 0.2)}
        rx={w * 0.75}
        ry={h * 0.55}
        fill={`url(#sheen${i})`}
      />
    </g>
  );
}

/** Panel `i`'s highlight band at x, y, `h` tall: inset by the corner radius, so a plain
 * rectangle clips it exactly like the rounded panel. */
export function Band({ i, x, y, h }: { i: number; x: number; y: number; h: number }) {
  return (
    <g>
      <defs>
        <linearGradient id={`band${i}`} gradientUnits="userSpaceOnUse" x1={n(x)} y1="0" x2={n(x + BAND)} y2="0">
          <stop offset="0" stopColor="#ffffff" stopOpacity="0" />
          <stop offset="0.5" stopColor="#ffffff" stopOpacity="0.6" />
          <stop offset="1" stopColor="#ffffff" stopOpacity="0" />
        </linearGradient>
      </defs>
      <rect x={n(x)} y={n(y)} width={BAND} height={h} fill={`url(#band${i})`} />
    </g>
  );
}

export function Face({ i, x, y, angle }: { i: number; x: number; y: number; angle: number }) {
  const f = FACES[i];
  return (
    <g>
      <path d={polygon(x, y, f.r, f.sides, angle)} fill={f.fill} />
      <path d={polygon(x, y, f.r * 0.55, f.sides, angle + 180 / f.sides)} fill={f.inner} />
    </g>
  );
}

/** A made-up mark at 0,0: a ring, a dot and three rising bars. */
export function Logo() {
  const bars = [0, 1, 2].map((k) => {
    const x = 120 + k * 58;
    const top = 100 - (44 + k * 24);
    return <path d={`M ${x + 16} ${top} L ${x + 52} ${top} L ${x + 36} 100 L ${x} 100 Z`} fill="url(#logoBars)" />;
  });
  return (
    <g>
      <defs>
        <linearGradient id="logoBars" gradientUnits="userSpaceOnUse" x1="120" y1="0" x2="290" y2="0">
          <stop offset="0" stopColor="#a5b4fc" />
          <stop offset="1" stopColor="#f0abfc" />
        </linearGradient>
      </defs>
      <circle cx="55" cy="55" r="38" fill="none" stroke="#f8fafc" strokeWidth="12" />
      <circle cx="55" cy="55" r="13" fill="#f472b6" />
      {bars}
    </g>
  );
}
