import { Easing, interpolate, spring, useTime } from "gve"

// A blank 16:9 start: one centered title that rises in. Replace it with your video.
export const meta = { width: 1920, height: 1080, fps: 30, duration: 4 }

const clamp = { extrapolateLeft: "clamp", extrapolateRight: "clamp" } as const

export default function Video() {
  const t = useTime()
  const rise = spring({ t, delay: 0.2, config: { damping: 16 } })
  const subtitle = interpolate(t, [0.7, 1.3], [0, 1], { ...clamp, easing: Easing.out(Easing.cubic) })
  return (
    <div class="size-full flex flex-col items-center justify-center gap-6 bg-linear-to-br from-slate-950 to-indigo-950 text-white">
      <h1 class="text-9xl font-bold tracking-tight" style={{ opacity: rise, y: (1 - rise) * 40 }}>
        Your video
      </h1>
      <p class="text-4xl text-slate-400" style={{ opacity: subtitle, y: (1 - subtitle) * 16 }}>
        Edit scene.tsx, then gve check and gve sheet
      </p>
    </div>
  )
}
