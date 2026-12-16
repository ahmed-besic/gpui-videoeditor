// Blur benchmark: 8 non-overlapping glass cards (backdrop-blur) at the same draw order
// over an animated backdrop, plus blurred elements and text shadows. 1080p, 2 s (60 frames).

import { useTime } from "gve";

export const meta = { width: 1920, height: 1080, fps: 30, duration: 2 };

const STRIPES = [
  "bg-rose-500",
  "bg-amber-400",
  "bg-sky-500",
  "bg-indigo-900",
  "bg-emerald-400",
  "bg-violet-600",
];

const CARDS = [
  { title: "Latency", value: "12.4 ms", blur: "backdrop-blur-xl" },
  { title: "Throughput", value: "78.2 fps", blur: "backdrop-blur-xl" },
  { title: "Memory", value: "388 MB", blur: "backdrop-blur-md" },
  { title: "Quality", value: "44.3 dB", blur: "backdrop-blur-md" },
  { title: "Frames", value: "300", blur: "backdrop-blur-xl" },
  { title: "Threads", value: "4", blur: "backdrop-blur-lg" },
  { title: "Shaders", value: "8", blur: "backdrop-blur-xl" },
  { title: "Passes", value: "1", blur: "backdrop-blur-sm" },
];

export default function BlurBench() {
  const t = useTime();
  const shift = -((t * 120) % 240);
  return (
    <div class="relative size-full overflow-hidden bg-slate-950 text-white">
      <div class="absolute inset-y-0 left-0 flex w-[2400px]" style={{ x: shift }}>
        {Array.from({ length: 30 }, (_, i) => (
          <div class={`h-full w-20 ${STRIPES[i % STRIPES.length]}`} />
        ))}
      </div>
      <div
        class="absolute left-[140px] top-[90px] size-48 rounded-full bg-fuchsia-500/80 blur-xl"
        style={{ x: 80 * Math.sin(t * 2), y: 40 * Math.cos(t * 2) }}
      />
      <div
        class="absolute right-[160px] bottom-[80px] size-56 rounded-full bg-cyan-400/80 blur-2xl"
        style={{ x: -60 * Math.cos(t * 1.8), y: -30 * Math.sin(t * 1.8) }}
      />
      <div class="absolute inset-0 flex flex-col justify-between p-14">
        <h1 class="text-6xl font-bold text-shadow-[0_4px_12px_rgb(0_0_0/0.8)]">
          Backdrop Blur Benchmark
        </h1>
        <div class="grid grid-cols-4 gap-8">
          {CARDS.map((card, i) => (
            <div
              class={`flex h-[290px] flex-col justify-between rounded-3xl border border-white/25 bg-white/12 p-8 ${card.blur}`}
              style={{ y: 8 * Math.sin(t * 3 + i * 0.7) }}
            >
              <div class="text-2xl font-medium text-white/80 text-shadow-sm">{card.title}</div>
              <div class="text-5xl font-bold tabular-nums text-shadow-md">{card.value}</div>
            </div>
          ))}
        </div>
        <p class="text-2xl text-white/90 text-shadow-lg">
          Eight glass cards over moving stripes, two blurred orbs, and shadowed captions.
        </p>
      </div>
    </div>
  );
}
