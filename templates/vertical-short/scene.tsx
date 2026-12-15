import { Captions, cuesToWords, Easing, linearTiming, slide, TransitionSeries } from "gve"
import { Background, CodeBlock, Counter, KineticText, ProgressBar } from "gve/kit"

// 9:16 social clip: a hook, three quick beats, a call to action, and big captions.
export const meta = { width: 1080, height: 1920, fps: 30, duration: 13 }

// The voiceover script with rough timings; cuesToWords shares each line's time among its words.
// Real word timestamps (a transcriber's JSON) drop straight into <Captions words={…}>.
const words = cuesToWords([
  { start: 2.6, end: 4.8, text: "Write them as code instead." },
  { start: 5.2, end: 7.4, text: "Every frame is a function of time." },
  { start: 7.8, end: 9.8, text: "Change a line, render again." },
  { start: 10.3, end: 12.5, text: "Follow for part two." },
])

const timing = linearTiming({ duration: 0.4, easing: Easing.out(Easing.cubic) })
const up = slide({ direction: "from-bottom" })

const code = `export default function Video() {
  const t = useTime()
  return <h1>{t.toFixed(1)}s</h1>
}`

export default function Short() {
  return (
    <div class="size-full text-white">
      <Background preset="dots" colors={["#1e1b4b", "#4a044e"]} />
      <TransitionSeries>
        <TransitionSeries.Sequence duration={2.8} name="Hook" class="flex flex-col justify-center px-[8%] pb-[20%]">
          <KineticText text="Stop editing videos by hand" effect="pop" stagger={0.12} class="text-9xl leading-none" />
        </TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={up} timing={timing} />
        <TransitionSeries.Sequence duration={3} name="Code" class="flex flex-col justify-center px-[8%] pb-[30%]">
          <CodeBlock code={code} title="video.tsx" typewriter={50} delay={0.2} class="text-4xl" />
        </TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={up} timing={timing} />
        <TransitionSeries.Sequence duration={3} name="Time" class="flex flex-col items-center justify-center gap-6 pb-[30%]">
          <div class="text-5xl font-semibold text-fuchsia-300">t =</div>
          <Counter value={2.6} decimals={2} suffix="s" duration={2.6} delay={0.2} easing={Easing.linear} class="font-mono text-[200px] leading-none" />
        </TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={up} timing={timing} />
        <TransitionSeries.Sequence duration={2.8} name="Render" class="flex flex-col justify-center gap-10 px-[8%] pb-[30%]">
          <CodeBlock code="$ gve render short.tsx -o short.mp4" lang="bash" title="terminal" class="text-3xl" />
          <ProgressBar duration={2} delay={0.1} class="h-6" barClass="bg-fuchsia-400" />
          <Counter value={100} suffix="% rendered" duration={2} delay={0.1} easing={Easing.linear} class="text-6xl text-center" />
        </TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={up} timing={timing} />
        <TransitionSeries.Sequence duration={3} name="CTA" class="flex flex-col items-center justify-center gap-12 px-[8%] pb-[30%]">
          <KineticText text="Follow for part 2" stagger={0.1} class="text-9xl leading-none" />
          <div class="px-10 py-4 rounded-full bg-white text-slate-950 text-5xl font-bold">@gve.video</div>
        </TransitionSeries.Sequence>
      </TransitionSeries>
      <Captions words={words} look="box" maxChars={18} maxGap={0.3} class="bottom-[22%] text-7xl" highlightClass="bg-fuchsia-600" />
      <ProgressBar class="absolute top-[4%] inset-x-[8%] h-2" barClass="bg-white" />
    </div>
  )
}
