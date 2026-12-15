// M0 benchmark scene: 12 animated cards, a title, 20 animated text lines, one rotating star.
// Plain data in, plain data out: frame(t) is a pure function of t.

export const meta = { width: 1920, height: 1080, fps: 30, duration: 10 };

const h = (type, props, ...children) => ({ type, props, children: children.flat() });

const hex = (n) => Math.round(Math.min(255, Math.max(0, n))).toString(16).padStart(2, "0");

// HSL (degrees, 0..1, 0..1) to #rrggbb.
function hsl(hue, s, l) {
  const k = (n) => (n + hue / 30) % 12;
  const a = s * Math.min(l, 1 - l);
  const f = (n) => l - a * Math.max(-1, Math.min(k(n) - 3, Math.min(9 - k(n), 1)));
  return `#${hex(f(0) * 255)}${hex(f(8) * 255)}${hex(f(4) * 255)}`;
}

function star(size, points, inner) {
  const c = size / 2;
  const d = [];
  for (let i = 0; i < points * 2; i++) {
    const r = i % 2 === 0 ? c : c * inner;
    const a = (Math.PI * i) / points - Math.PI / 2;
    d.push(`${i === 0 ? "M" : "L"} ${(c + r * Math.cos(a)).toFixed(2)} ${(c + r * Math.sin(a)).toFixed(2)}`);
  }
  return d.join(" ") + " Z";
}

const STAR = star(280, 5, 0.45);
const LINE = "the quick brown fox jumps over the lazy dog";

export default function frame({ t, width, height }) {
  const cards = [];
  for (let i = 0; i < 12; i++) {
    const col = i % 4;
    const row = Math.floor(i / 4);
    cards.push(
      h("div", {
        x: 860 + col * 250 + 40 * Math.sin(t * 1.2 + i),
        y: 230 + row * 190 + 30 * Math.cos(t * 0.9 + i * 0.7),
        w: 220,
        h: 160,
        radius: 24,
        bg: hsl((i * 30 + t * 40) % 360, 0.65, 0.55),
        opacity: 0.55 + 0.45 * Math.sin(t * 1.5 + i * 0.5),
      }),
    );
  }

  const lines = [];
  for (let i = 0; i < 20; i++) {
    lines.push(
      h(
        "div",
        { x: 96 + 30 * Math.sin(t * 2 + i * 0.3), y: 230 + i * 40 },
        h("text", { size: 26, color: hsl((i * 18 + t * 60) % 360, 0.7, 0.7) }, `${String(i + 1).padStart(2, "0")}  ${LINE}`),
      ),
    );
  }

  return h(
    "div",
    { x: 0, y: 0, w: width, h: height, bg: "#0b0d12" },
    ...cards,
    h(
      "div",
      { x: 96, y: 50 + 12 * Math.sin(t * 1.5) },
      h("text", { size: 120, weight: 600, color: hsl((t * 36) % 360, 0.8, 0.75) }, "Motion Benchmark"),
    ),
    ...lines,
    h("path", { x: 1460, y: 780, w: 280, h: 280, d: STAR, fill: "#ffd166", rotate: t * 36 }),
  );
}
