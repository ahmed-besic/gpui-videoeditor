// The M0 benchmark scene (scene.js) on the M1 runtime: 12 animated cards, a title,
// 20 animated text lines and one rotating star. A pure function of time.

import { useTime } from "gve";

export const meta = { width: 1920, height: 1080, fps: 30, duration: 10 };

const hex = (n: number) => Math.round(Math.min(255, Math.max(0, n))).toString(16).padStart(2, "0");

// HSL (degrees, 0..1, 0..1) to #rrggbb.
function hsl(hue: number, s: number, l: number) {
  const k = (n: number) => (n + hue / 30) % 12;
  const a = s * Math.min(l, 1 - l);
  const f = (n: number) => l - a * Math.max(-1, Math.min(k(n) - 3, Math.min(9 - k(n), 1)));
  return `#${hex(f(0) * 255)}${hex(f(8) * 255)}${hex(f(4) * 255)}`;
}

function star(size: number, points: number, inner: number) {
  const c = size / 2;
  const d: string[] = [];
  for (let i = 0; i < points * 2; i++) {
    const r = i % 2 === 0 ? c : c * inner;
    const a = (Math.PI * i) / points - Math.PI / 2;
    d.push(`${i === 0 ? "M" : "L"} ${(c + r * Math.cos(a)).toFixed(2)} ${(c + r * Math.sin(a)).toFixed(2)}`);
  }
  return d.join(" ") + " Z";
}

const STAR = star(280, 5, 0.45);
const LINE = "the quick brown fox jumps over the lazy dog";

export default function Benchmark() {
  const t = useTime();
  return (
    <div class="relative size-full bg-[#0b0d12]">
      {Array.from({ length: 12 }, (_, i) => (
        <div
          class="absolute h-[160px] w-[220px] rounded-3xl"
          style={{
            x: 860 + (i % 4) * 250 + 40 * Math.sin(t * 1.2 + i),
            y: 230 + Math.floor(i / 4) * 190 + 30 * Math.cos(t * 0.9 + i * 0.7),
            backgroundColor: hsl((i * 30 + t * 40) % 360, 0.65, 0.55),
            opacity: 0.55 + 0.45 * Math.sin(t * 1.5 + i * 0.5),
          }}
        />
      ))}
      <h1
        class="absolute text-[120px] font-semibold"
        style={{ x: 96, y: 50 + 12 * Math.sin(t * 1.5), color: hsl((t * 36) % 360, 0.8, 0.75) }}
      >
        Motion Benchmark
      </h1>
      {Array.from({ length: 20 }, (_, i) => (
        <p
          class="absolute text-[26px]"
          style={{ x: 96 + 30 * Math.sin(t * 2 + i * 0.3), y: 230 + i * 40, color: hsl((i * 18 + t * 60) % 360, 0.7, 0.7) }}
        >
          {String(i + 1).padStart(2, "0")} {LINE}
        </p>
      ))}
      <svg class="absolute size-[280px]" style={{ x: 1460, y: 780, rotate: t * 36 }} viewBox="0 0 280 280">
        <path d={STAR} fill="#ffd166" />
      </svg>
    </div>
  );
}
