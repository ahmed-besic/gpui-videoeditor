// Perspective & text-heavy benchmark: 3D perspective cards + dense text grid (to measure both
// projective transform cost and primitive instance-size impact on text-heavy frames). 1080p, 3 s (90 frames).

import { useTime } from "gve";

export const meta = { width: 1920, height: 1080, fps: 30, duration: 3 };

const LINES = Array.from(
  { length: 28 },
  (_, i) =>
    `${String(i + 1).padStart(2, "0")}  render_frame(scene, t) -> layout -> prepaint -> paint -> wgpu -> yuv420p -> x264 [ok]`,
);

export default function PerspectiveBench() {
  const t = useTime();
  return (
    <div class="relative size-full overflow-hidden bg-[#0a0d14] p-12 text-white flex gap-10">
      <div class="w-[740px] flex flex-col justify-between">
        <div class="grid grid-cols-2 gap-8">
          {Array.from({ length: 4 }, (_, i) => {
            const angle = -35 + 70 * (0.5 + 0.5 * Math.sin(t * 2 + i * 0.9));
            return (
              <div class="h-[340px] perspective-[900px]">
                <div
                  class="relative size-full transform-3d rounded-3xl border-2 border-sky-400/50 bg-slate-900 p-7 shadow-xl flex flex-col justify-between"
                  style={{ rotateY: angle, rotateX: 12 * Math.cos(t * 1.5 + i) }}
                >
                  <div class="text-xl font-semibold text-sky-400">Card 0{i + 1}</div>
                  <div class="text-4xl font-bold">Perspective 3D</div>
                  <div class="text-lg text-slate-300">
                    Projective corners, borders, shadows, and grayscale transformed text.
                  </div>
                </div>
              </div>
            );
          })}
        </div>
        <div class="h-[220px] perspective-[700px] flex items-center justify-center">
          <div
            class="relative h-[170px] w-[520px] transform-3d"
            style={{ rotateY: t * 120 }}
          >
            <div class="absolute inset-0 flex items-center justify-center rounded-2xl bg-indigo-600 text-4xl font-bold backface-hidden">
              Front Face
            </div>
            <div class="absolute inset-0 flex items-center justify-center rounded-2xl bg-emerald-600 text-4xl font-bold rotate-y-180 backface-hidden">
              Back Face
            </div>
          </div>
        </div>
      </div>

      <div class="flex-1 min-w-0 rounded-2xl border border-white/10 bg-slate-950 p-8 flex flex-col justify-between">
        <div class="text-3xl font-bold text-slate-100">Text-Heavy Telemetry Stream</div>
        <div class="flex flex-col gap-1.5 font-mono text-[17px] leading-snug text-slate-300">
          {LINES.map((line, i) => (
            <div style={{ x: 6 * Math.sin(t * 3 + i * 0.25) }}>{line}</div>
          ))}
        </div>
      </div>
    </div>
  );
}
