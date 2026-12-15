import { Captions, Easing, fade, interpolate, linearTiming, slide, TransitionSeries, useTime } from "gve"
import { Background, BarChart, KineticText, ProgressBar, TitleCard } from "gve/kit"
import words from "./words.json"

// 16:9 explainer: title → three points → chart → outro, with captions from word timings.
export const meta = { width: 1920, height: 1080, fps: 30, duration: 19 }

const points = [
  // `at`: seconds into the Points scene, when the voiceover reaches the point.
  { icon: "code", title: "Write TSX", body: "Each scene is a component with Tailwind classes.", at: 0.8 },
  { icon: "clock", title: "Pure time", body: "Every frame is a function of t, in seconds.", at: 3.4 },
  { icon: "film", title: "Render", body: "One native binary turns it into an MP4.", at: 6.2 },
] as const

const weekly = [
  { label: "Week 1", value: 12 },
  { label: "Week 2", value: 19 },
  { label: "Week 3", value: 31 },
  { label: "Week 4", value: 46 },
]

const timing = linearTiming({ duration: 0.6, easing: Easing.inOut(Easing.cubic) })
// Scenes are transparent over one shared background, so the exiting scene must fade out too.
const crossfade = fade({ shouldFadeOutExitingScene: true })

export default function Video() {
  return (
    <div class="size-full text-white">
      <Background preset="grid" colors={["#020617", "#172554"]} />
      <TransitionSeries>
        <TransitionSeries.Sequence duration={3.8} name="Title">
          <TitleCard eyebrow="Explainer" title="How GVE makes videos" subtitle="Code in, MP4 out" delay={0.2} class="pb-[8%]" />
        </TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={slide({ direction: "from-right" })} timing={timing} />
        <TransitionSeries.Sequence duration={8.2} name="Points">
          <Points />
        </TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={slide({ direction: "from-bottom" })} timing={timing} />
        <TransitionSeries.Sequence duration={4.2} name="Chart">
          <div class="absolute inset-0 flex flex-col px-[8%] pt-[6%] gap-8">
            <div class="text-5xl font-bold">Videos shipped per week</div>
            <BarChart data={weekly} highlight={3} delay={0.5} class="h-[600px]" />
          </div>
        </TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={crossfade} timing={timing} />
        <TransitionSeries.Sequence duration={4.6} name="Outro">
          <div class="absolute inset-0 flex flex-col items-center justify-center gap-10 pb-[8%]">
            <KineticText text="Your next video is a file." delay={0.2} class="text-8xl" />
            <KineticText text="gve render scene.tsx" effect="fade" delay={1.4} class="font-mono font-normal text-4xl text-sky-300" />
          </div>
        </TransitionSeries.Sequence>
      </TransitionSeries>
      <Captions words={words} look="karaoke" maxChars={42} maxGap={0.25} class="bottom-[5%] text-5xl gap-x-3" highlightClass="text-sky-300" />
      <ProgressBar class="absolute top-0 inset-x-0 h-1.5 rounded-none bg-white/10" barClass="bg-sky-400 rounded-none" />
    </div>
  )
}

/** The three points: a heading, then cards rising in one by one. */
function Points() {
  const t = useTime()
  return (
    <div class="absolute inset-0 flex flex-col items-center justify-center gap-16 px-[8%] pb-[8%]">
      <KineticText text="Three ideas" delay={0.4} class="text-6xl" />
      <div class="flex gap-10 w-full">
        {points.map((point) => {
          const p = interpolate(t, [point.at, point.at + 0.6], [0, 1], { easing: Easing.out(Easing.cubic), extrapolateLeft: "clamp", extrapolateRight: "clamp" })
          return (
            <div class="flex-1 min-w-0 flex flex-col gap-6 p-10 rounded-3xl bg-white/5 border border-white/10" style={{ opacity: p, y: (1 - p) * 60 }}>
              <div class="size-20 rounded-2xl bg-sky-400/15 text-sky-300 flex items-center justify-center">
                <Icon name={point.icon} />
              </div>
              <div class="text-4xl font-bold">{point.title}</div>
              <div class="text-2xl leading-normal text-white/70">{point.body}</div>
            </div>
          )
        })}
      </div>
    </div>
  )
}

/** Simple stroke icons in `currentColor`. */
function Icon({ name }: { name: (typeof points)[number]["icon"] }) {
  return (
    <svg viewBox="0 0 24 24" class="size-11" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round">
      {name === "code" && <path d="M8 7l-5 5 5 5M16 7l5 5-5 5M13.5 5l-3 14" />}
      {name === "clock" && <path d="M12 7v5l3 2M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0z" />}
      {name === "film" && <path d="M4 5h16v14H4zM10 9l5 3-5 3z" />}
    </svg>
  )
}
