// The transparent variant: no background, so mov-prores4444, webm-vp9-alpha, png-seq and gif
// keep alpha. A small clip in a card and a rotating title over nothing.
import { interpolate } from "gve";

export const meta = { width: 640, height: 360, fps: 30, duration: 3 };

export default function Overlay({ t }: { t: number }) {
  return (
    <div class="relative size-full">
      <div
        class="absolute left-[340px] top-[150px] w-[260px] rounded-xl bg-white/80 p-2"
        style={{ opacity: interpolate(t, [0, 0.5], [0, 1], { extrapolateRight: "clamp" }) }}
      >
        <video src="clip.mp4" trimStart={0.5} volume={0.5} class="w-full rounded-lg" />
      </div>
      <h1 class="absolute left-[40px] top-[60px] text-4xl font-bold text-amber-300" style={{ rotate: t * -30 }}>
        Overlay
      </h1>
    </div>
  );
}
