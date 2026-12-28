import { Easing, interpolate, useTime } from "gve"
import { Morph, tex, Write } from "gve/math"

// 16:9 maths explainer: why the slope of x² is 2x. A graph on the left, its algebra on the right.
export const meta = { width: 1920, height: 1080, fps: 30, duration: 16 }

const X = "#58c4dd", H = "#ffd866", CURVE = "#83c167"
const colors = { x: X, h: H }

// ---- The algebra: each step is written or grows out of the one before it -----------------------
const at = { x: 1410, y: 500, size: 110 }
const STEPS = [
  { from: 3.6, glyphs: tex(String.raw`\frac{(x+h)^2 - x^2}{h}`, at), note: "The slope between two points, h apart" },
  { from: 6.4, glyphs: tex(String.raw`\frac{2xh + h^2}{h}`, at), note: "Expand the square: x² cancels" },
  { from: 8.6, glyphs: tex(String.raw`2x + h`, at), note: "Divide by h" },
  { from: 12.6, glyphs: tex(String.raw`2x`, { ...at, size: 170 }), note: "At a single point, h is 0" },
]

function Algebra() {
  const t = useTime()
  const i = STEPS.filter((step) => t >= step.from).length - 1
  if (i < 0) return null
  const step = STEPS[i]!, before = STEPS[i - 1]
  return (
    <div class="absolute inset-0">
      <svg viewBox="0 0 1920 1080" class="absolute inset-0">
        {before
          ? <Morph from={before.glyphs} to={step.glyphs} delay={step.from} duration={1.3} colors={colors} />
          : <Write glyphs={step.glyphs} delay={step.from} colors={colors} />}
      </svg>
      <div class="absolute left-[960px] top-[720px] w-[900px] text-center text-5xl text-white/70" style={{ opacity: ease(t, step.from, 0.5) }}>
        {step.note}
      </div>
    </div>
  )
}

// ---- The graph -----------------------------------------------------------------------------------
const px = (x: number) => 200 + x * 330
const py = (y: number) => 900 - y * 125
const ease = (t: number, start: number, duration: number) =>
  interpolate(t, [start, start + duration], [0, 1], { easing: Easing.inOut(Easing.cubic), extrapolateLeft: "clamp", extrapolateRight: "clamp" })

/** Drawn once, then still: an `<svg>` of its own, so the moving line doesn't redraw it. */
function Curve() {
  const end = 2.4 * ease(useTime(), 0.6, 1.8)
  const points = Array.from({ length: 81 }, (_, i) => (end * i) / 80)
  return (
    <svg viewBox="0 0 1920 1080" class="absolute inset-0">
      <path d="M200 140V900H1010" fill="none" stroke="#ffffff" strokeOpacity="0.4" strokeWidth="3" />
      {end > 0 && <path d={"M" + points.map((x) => `${px(x).toFixed(1)} ${py(x * x).toFixed(1)}`).join("L")} fill="none" stroke={CURVE} strokeWidth="7" strokeLinecap="round" />}
      <Write glyphs={tex("y = x^2", { x: 840, y: 180, size: 64 })} delay={1.8} colors={colors} />
    </svg>
  )
}

/** The line through (x, x²) and (x+h, (x+h)²). As h goes to 0 it becomes the tangent. */
function Secant() {
  const t = useTime()
  const shown = ease(t, 2.8, 0.6)
  if (shown === 0) return null
  const x = 0.9, h = 1.2 * (1 - ease(t, 10, 2.4)), slope = 2 * x + h
  const y = (at: number) => x * x + slope * (at - x)
  const dot = (at: number, color: string) => <circle cx={px(at).toFixed(1)} cy={py(at * at).toFixed(1)} r="13" fill={color} />
  const label = Math.min(1, h / 0.4)
  return (
    <svg viewBox="0 0 1920 1080" class="absolute inset-0" style={{ opacity: shown }}>
      <path d={`M${px(0.45)} ${py(y(0.45)).toFixed(1)}L${px(2.3)} ${py(y(2.3)).toFixed(1)}`} stroke="#ffffff" strokeWidth="5" strokeLinecap="round" />
      <path d={`M${px(x)} ${py(x * x)}V900M${px(x + h).toFixed(1)} ${py((x + h) ** 2).toFixed(1)}V900`} stroke="#ffffff" strokeOpacity="0.4" strokeWidth="3" strokeDasharray="4 12" />
      {dot(x + h, H)}
      {dot(x, X)}
      <Write glyphs={tex("x", { x: px(x), y: 960, size: 56 })} delay={3} colors={colors} />
      <g transform={`translate(${px(x + h).toFixed(1)} 960)`}>
        <Write glyphs={tex("x + h", { size: 56 })} delay={3} colors={colors} opacity={label} />
      </g>
    </svg>
  )
}

export default function Slope() {
  return (
    <div class="size-full bg-[#0c0f14] text-white">
      <Curve />
      <Secant />
      <Algebra />
    </div>
  )
}
