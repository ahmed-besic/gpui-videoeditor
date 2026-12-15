import { Easing, fade, linearTiming, parseCSV, slide, TransitionSeries } from "gve"
import { Background, BarChart, Counter, LineChart, TitleCard } from "gve/kit"
import csv from "./data.csv"

// 16:9 data story from a CSV: title → monthly line with a callout on the peak → quarterly bars → rolling totals.
// The numbers are sample data for a fictional coffee shop; replace data.csv with yours.
export const meta = { width: 1920, height: 1080, fps: 30, duration: 16 }

const rows = parseCSV(csv, { numbers: true }).map((row) => ({
  month: String(row.month),
  revenue: Number(row.revenue),
  cups: Number(row.cups),
}))
const monthly = rows.map((row) => ({ label: row.month, value: row.revenue }))
const quarterly = [0, 1, 2, 3].map((q) => ({
  label: `Q${q + 1}`,
  value: rows.slice(q * 3, q * 3 + 3).reduce((sum, row) => sum + row.revenue, 0),
}))
const best = quarterly.reduce((top, q, i) => (q.value > quarterly[top]!.value ? i : top), 0)
const total = rows.reduce((sum, row) => sum + row.revenue, 0)
const cups = rows.reduce((sum, row) => sum + row.cups, 0)

const peak = rows.reduce((top, row, i) => (row.revenue > rows[top]!.revenue ? i : top), 0)

const timing = linearTiming({ duration: 0.5, easing: Easing.inOut(Easing.cubic) })
// Scenes are transparent over one shared background, so the exiting scene must fade out too.
const crossfade = fade({ shouldFadeOutExitingScene: true })

export default function DataStory() {
  return (
    <div class="size-full text-white">
      <Background preset="gradient" colors={["#022c22", "#0f172a"]} />
      <TransitionSeries>
        <TransitionSeries.Sequence duration={3.2} name="Title">
          <TitleCard eyebrow="Data story" title="A year at Acme Coffee" subtitle="Monthly revenue, 2024 · sample data" class="pb-[6%]" />
        </TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={crossfade} timing={timing} />
        <TransitionSeries.Sequence duration={6} name="Monthly">
          <div class="absolute left-[120px] top-[80px] text-5xl font-bold">Revenue by month ($k)</div>
          <div class="absolute left-[120px] top-[200px]">
            <LineChart
              data={monthly}
              width={1500}
              height={640}
              color="#34d399"
              delay={0.4}
              duration={2.6}
              format={{ prefix: "$", suffix: "k" }}
              callout={{ index: peak, label: "Iced drinks launch", color: "#fbbf24" }}
            />
          </div>
        </TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={slide({ direction: "from-right" })} timing={timing} />
        <TransitionSeries.Sequence duration={4.5} name="Quarterly">
          <div class="absolute inset-0 flex flex-col px-[6%] pt-[5%] gap-8">
            <div class="text-5xl font-bold">Summer carried the year</div>
            <BarChart data={quarterly} highlight={best} barClass="bg-emerald-400/40" highlightClass="bg-emerald-400" format={{ prefix: "$", suffix: "k" }} delay={0.4} class="h-[680px]" />
          </div>
        </TransitionSeries.Sequence>
        <TransitionSeries.Transition presentation={crossfade} timing={timing} />
        <TransitionSeries.Sequence duration={3.8} name="Totals">
          <div class="absolute inset-0 flex items-center justify-center gap-40">
            <div class="flex flex-col items-center gap-4">
              <Counter value={total * 1000} prefix="$" compact mode="roll" delay={0.2} duration={2} class="text-9xl text-emerald-400" />
              <div class="text-3xl text-white/70">revenue in 2024</div>
            </div>
            <div class="flex flex-col items-center gap-4">
              <Counter value={cups} mode="roll" delay={0.4} duration={2} class="text-9xl" />
              <div class="text-3xl text-white/70">cups sold</div>
            </div>
          </div>
        </TransitionSeries.Sequence>
      </TransitionSeries>
    </div>
  )
}
