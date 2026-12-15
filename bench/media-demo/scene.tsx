// Media demo: a trimmed video clip (with its own audio), music that ducks while the clip plays,
// and a rotating title. Run ./make-fixtures.sh first.
import { Sequence, interpolate } from "gve";

export const meta = { width: 1280, height: 720, fps: 30, duration: 3 };

const clamp = { extrapolateLeft: "clamp", extrapolateRight: "clamp" } as const;

export default function MediaDemo({ t }: { t: number }) {
  // Full volume, ducked under the clip from 0.2 s, back up as it ends.
  const music = interpolate(t, [0, 0.2, 0.4, 2.55, 2.85], [0.8, 0.8, 0.2, 0.2, 0.8], clamp);
  return (
    <div class="relative size-full bg-slate-900">
      <audio src="tone.wav" volume={music} />
      {/* The clip's flash (2.0 s in the file) lands on frame 51 (1.7 s), with its click. */}
      <Sequence from={0.2} duration={2.5}>
        <video
          src="clip.mp4"
          trimStart={0.5}
          class="absolute left-[160px] top-[110px] h-[500px] w-[960px] rounded-2xl object-cover"
        />
      </Sequence>
      <h1
        class="absolute left-[480px] top-[330px] w-[320px] text-center text-5xl font-bold tracking-wide text-white"
        style={{ rotate: t * 40 }}
      >
        GVE media
      </h1>
    </div>
  );
}
