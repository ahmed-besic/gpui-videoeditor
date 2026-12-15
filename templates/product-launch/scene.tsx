import { Easing, fade, linearTiming, Sequence, slide, Transition, TransitionSeries } from "gve"
import type { Child } from "gve"
import { Background, BarChart, Callout, CodeBlock, KineticText, LogoReveal, ProgressBar, TitleCard } from "gve/kit"

// 16:9 product launch: logo reveal → three feature cards → call to action.
// "Acme Flow" is a placeholder: swap in your product, logo (an <img src> or inline <svg>) and copy.
export const meta = { width: 1920, height: 1080, fps: 30, duration: 16 }

const timing = linearTiming({ duration: 0.5, easing: Easing.inOut(Easing.cubic) })
// Scenes are transparent over one shared background, so the exiting scene must fade out too.
const crossfade = fade({ shouldFadeOutExitingScene: true })
const next = slide({ direction: "from-right" })

export default function Launch() {
  return (
    <div class="size-full text-white">
      <Background preset="gradient" colors={["#020617", "#2e1065"]} />
      <TransitionSeries>
        <TransitionSeries.Sequence duration={3.6} name="Logo">
          <LogoReveal title="Acme Flow" delay={0.2}>
            <Logo />
          </LogoReveal>
        </TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={crossfade} timing={timing} />
        <TransitionSeries.Sequence duration={3.6} name="Preview">
          <Feature index={1} title="Live preview" body="Every change shows up on the next frame. Scrub anywhere.">
            <PreviewMock />
          </Feature>
        </TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={next} timing={timing} />
        <TransitionSeries.Sequence duration={3.6} name="Data">
          <Feature index={2} title="Charts from data" body="Point it at a CSV and the bars grow themselves.">
            <div class="w-[760px] p-10 rounded-3xl bg-slate-950/70 border border-white/10">
              <BarChart
                data={[{ label: "Q1", value: 24 }, { label: "Q2", value: 38 }, { label: "Q3", value: 51 }, { label: "Q4", value: 72 }]}
                highlight={3}
                highlightClass="bg-violet-400"
                barClass="bg-white/25"
                delay={0.6}
                class="h-[420px] pl-28"
              />
            </div>
          </Feature>
        </TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={next} timing={timing} />
        <TransitionSeries.Sequence duration={3.6} name="Code">
          <Feature index={3} title="Code you own" body="Plain TSX files. Review them, diff them, ship them.">
            <CodeBlock
              title="launch.tsx"
              code={`<Sequence from={2} duration={3}>\n  <TitleCard title="Hello" />\n</Sequence>`}
              typewriter={40}
              delay={0.6}
              class="w-[760px] text-3xl"
            />
          </Feature>
        </TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={crossfade} timing={timing} />
        <TransitionSeries.Sequence duration={3.6} name="CTA">
          <TitleCard eyebrow="Available today" title="Start making videos" subtitle="acme.example/flow" class="pb-[10%]" subtitleClass="font-mono text-violet-300" />
          <Sequence from={0.9}>
            <div class="absolute inset-x-0 bottom-[24%] flex justify-center">
              <Transition in={fade()} class="px-14 py-5 rounded-full bg-violet-500 text-4xl font-bold shadow-2xl">
                Try it free
              </Transition>
            </div>
          </Sequence>
        </TransitionSeries.Sequence>
      </TransitionSeries>
    </div>
  )
}

/** A feature slide: copy on the left, a visual on the right. */
function Feature({ index, title, body, children }: { index: number; title: string; body: string; children: Child }) {
  return (
    <div class="absolute inset-0 flex items-center gap-20 px-[7%]">
      <div class="flex-1 min-w-0 flex flex-col gap-6">
        <div class="text-3xl font-bold text-violet-400">0{index}</div>
        <KineticText text={title} delay={0.15} class="justify-start text-7xl" />
        <div class="text-3xl leading-normal text-white/70">{body}</div>
      </div>
      {children}
    </div>
  )
}

/** A mock editor: a canvas, a timeline with a moving playhead, and a callout on the timeline. */
function PreviewMock() {
  return (
    <div class="relative w-[760px] flex flex-col rounded-3xl bg-slate-950/80 border border-white/10">
      <div class="h-[380px] m-6 rounded-2xl bg-linear-to-br from-violet-500 to-sky-400 flex items-center justify-center">
        <div class="text-6xl font-bold">Frame 42</div>
      </div>
      <div class="flex items-center gap-4 px-6 pb-8">
        <div class="text-xl font-mono text-white/60">00:01.4</div>
        <ProgressBar duration={2.6} delay={0.6} class="flex-1 h-3" barClass="bg-violet-400" />
      </div>
      <Callout x={120} y={418} width={620} height={48} label="Scrub anywhere" color="#a78bfa" delay={1.2} />
    </div>
  )
}

/** The placeholder logo: a rounded square with a wave. */
function Logo() {
  return (
    <svg viewBox="0 0 120 120" class="size-44">
      <defs>
        <linearGradient id="g" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0" stopColor="#a78bfa" />
          <stop offset="1" stopColor="#38bdf8" />
        </linearGradient>
      </defs>
      <rect width="120" height="120" rx="30" fill="url(#g)" />
      <path d="M22 70c12-20 24-20 38 0s26 20 38 0" fill="none" stroke="white" strokeWidth="10" strokeLinecap="round" />
    </svg>
  )
}
