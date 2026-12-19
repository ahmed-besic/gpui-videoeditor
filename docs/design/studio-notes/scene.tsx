// Concept: how Studio notes (W52 issues) might look. Nothing here is built yet.
import { Easing, interpolate, Sequence, spring, useTime } from "gve"

export const meta = { width: 1920, height: 1080, fps: 30, duration: 49 }

const clamp = { extrapolateLeft: "clamp", extrapolateRight: "clamp" } as const
const ease = (T: number, a: number, b: number) =>
  interpolate(T, [a, b], [0, 1], { ...clamp, easing: Easing.inOut(Easing.cubic) })
const lin = (T: number, a: number, b: number) => interpolate(T, [a, b], [0, 1], clamp)
const between = (T: number, a: number, b: number) => T >= a && T < b
const typed = (text: string, T: number, a: number, b: number) =>
  text.slice(0, Math.round(text.length * lin(T, a, b)))
/** Fades in over 0.25 s from `a` and out over 0.25 s before `b`. */
const life = (T: number, a: number, b: number) => Math.min(lin(T, a, a + 0.25), 1 - lin(T, b - 0.25, b))

// Palette: black, hairlines, one accent.
const C = {
  bg: "#000000",
  panel: "#0a0a0a",
  raised: "#111111",
  line: "#1f1f1f",
  line2: "#2e2e2e",
  text: "#ededed",
  muted: "#a1a1a1",
  faint: "#666666",
  accent: "#3b82f6",
  ok: "#22c55e",
}
const TAG: Record<string, string> = { timing: "#f59e0b", motion: "#a855f7", text: "#3b82f6", layout: "#2dd4bf", color: "#ec4899", audio: "#94a3b8" }
const TAGS = Object.keys(TAG)
const MONO = "font-['Geist_Mono']"

// Layout (px on the 1920×1080 frame).
const TOP = 48
const PANEL_X = 1540
const VIDEO = { x: 50, y: 72, w: 1440, h: 810 }
const S = VIDEO.w / 1920
const INNER_DURATION = 8
const TL = { x: 24, w: 1492 }
const sx = (x: number) => VIDEO.x + x * S
const sy = (y: number) => VIDEO.y + y * S
const tx = (it: number) => TL.x + (it / INNER_DURATION) * TL.w

/** Piecewise path through [time, x, y] keys, eased per segment. */
function path(T: number, keys: [number, number, number][]): [number, number] {
  if (T <= keys[0][0]) return [keys[0][1], keys[0][2]]
  for (let i = 1; i < keys.length; i++) {
    const [t1, x1, y1] = keys[i]
    const [t0, x0, y0] = keys[i - 1]
    if (T <= t1) {
      const p = ease(T, t0, t1)
      return [x0 + (x1 - x0) * p, y0 + (y1 - y0) * p]
    }
  }
  const last = keys[keys.length - 1]
  return [last[1], last[2]]
}

// ───────────────────────── the user's video (what Studio previews) ─────────────────────────

const BARS = [0.42, 0.58, 0.71, 1]

type Edits = { title: number; bars: number; source: number }
const NONE: Edits = { title: 0, bars: 0, source: 0 }

/** `edits` 0..1 per agent change; `tt`/`bt` replay the title and bars at their own times. */
function Inner({ it, edits, tt = it, bt = it }: { it: number; edits: Edits; tt?: number; bt?: number }) {
  const titleStart = 1.4 - 0.9 * edits.title
  const tp = ease(tt, titleStart, titleStart + 0.5)
  const barDur = 2 - 1.4 * edits.bars
  const extras = lin(it, 3, 3.4)
  const m = edits.source
  return (
    <div class="absolute left-0 top-0 w-[1920px] h-[1080px] bg-linear-to-br from-[#0a1026] to-[#16204a]">
      <div class="absolute left-[160px] top-[110px] text-3xl font-semibold tracking-widest text-sky-400">Q4 REPORT</div>
      <div id="title" class="absolute left-[160px] top-[160px] text-8xl font-bold text-white whitespace-nowrap" style={{ opacity: tp, y: (1 - tp) * 40 }}>
        Revenue grew 40%
      </div>
      <div class="absolute left-[160px] top-[290px] text-4xl text-white/60" style={{ opacity: tp }}>Every region, every month</div>
      {BARS.map((b, i) => {
        const g = ease(bt, 3 + i * 0.12, 3 + i * 0.12 + barDur)
        return (
          <div>
            <div class="absolute w-[170px] rounded-t-xl bg-linear-to-t from-sky-600 to-sky-400" style={{ left: 160 + i * 240, top: 960 - 440 * b * g, height: 440 * b * g }} />
            <div class="absolute w-[170px] text-center text-2xl text-white/60" style={{ left: 160 + i * 240, top: 972 }}>{`Q${i + 1}`}</div>
          </div>
        )
      })}
      <div style={{ opacity: extras }}>
        <div class="absolute left-[1290px] flex gap-6 text-2xl text-white/70" style={{ top: 630 + 10 * m }}>
          <div class="flex items-center gap-2"><div class="size-5 rounded bg-sky-400" />Revenue</div>
          <div class="flex items-center gap-2"><div class="size-5 rounded bg-white/30" />Target</div>
        </div>
        <div class="absolute left-[1290px] font-bold text-emerald-400 whitespace-nowrap" style={{ top: 690 + 10 * m, fontSize: 72 + 24 * m }}>+40% YoY</div>
        <div style={{ opacity: 1 - m, x: -420 * m, y: 140 * m }}>
          <div class="absolute left-[1290px] top-[790px] w-[500px] text-3xl text-white/50">Source: internal finance, Q4 2026 (unaudited)</div>
          <div class="absolute left-[1290px] top-[900px] text-2xl text-white/40">All figures in EUR</div>
        </div>
        <div id="source" class="absolute left-[160px] top-[1022px] text-xl text-white/35 whitespace-nowrap" style={{ opacity: m, x: (1 - m) * 260, y: (1 - m) * -40 }}>
          Source: internal finance, Q4 2026 (unaudited) · All figures in EUR
        </div>
      </div>
    </div>
  )
}

// ───────────────────────── small UI pieces ─────────────────────────

/** 24×24 line icons, lucide-style. */
const ICON: Record<string, string> = {
  play: "M7 4.5v15l12-7.5z",
  pause: "M8 5v14M16 5v14",
  back: "M18 6l-8 6 8 6zM6 6v12",
  fwd: "M6 6l8 6-8 6zM18 6v12",
  loop: "M17 2l3 3-3 3M4 11V9a4 4 0 0 1 4-4h12M7 22l-3-3 3-3M20 13v2a4 4 0 0 1-4 4H4",
  check: "M5 12.5l4.5 4.5L19 7",
  msg: "M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z",
  bolt: "M13 2L4 14h7l-1 8 9-12h-7z",
}
function Icon({ name, size = 20, color = C.text, fill = false }: { name: string; size?: number; color?: string; fill?: boolean }) {
  return (
    <svg class="shrink-0" style={{ width: size, height: size }} viewBox="0 0 24 24">
      <path d={ICON[name]} fill={fill ? color : "none"} stroke={color} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  )
}

function Kbd({ k }: { k: string }) {
  return <div class={`rounded-md border px-2 py-0.5 text-[15px] ${MONO}`} style={{ borderColor: C.line2, color: C.muted, backgroundColor: C.raised }}>{k}</div>
}

function TagChip({ tag, on }: { tag: string; on: boolean }) {
  return (
    <div class="flex items-center gap-2 rounded-full border px-3 py-1 text-[17px]"
      style={{ borderColor: on ? "#ffffff40" : C.line2, backgroundColor: on ? "#ffffff14" : "transparent", color: on ? C.text : C.faint }}>
      <div class="size-2.5 rounded-full" style={{ backgroundColor: TAG[tag], opacity: on ? 1 : 0.6 }} />
      {tag}
    </div>
  )
}

function Toast({ T, a, b, issue, text, later }: { T: number; a: number; b: number; issue: string; text: string; later?: boolean }) {
  const o = life(T, a, b)
  if (o <= 0) return null
  return (
    <div class="absolute flex justify-center" style={{ left: VIDEO.x, top: VIDEO.y + 20, width: VIDEO.w, opacity: o, y: (1 - o) * -8 }}>
      <div class="flex items-center gap-3 rounded-xl border px-5 py-2.5 backdrop-blur-xl shadow-2xl" style={{ borderColor: "#ffffff1f", backgroundColor: "#000000b8" }}>
        <div class={`text-[19px] ${MONO}`} style={{ color: C.faint }}>{issue}</div>
        <div class="w-px h-5" style={{ backgroundColor: C.line2 }} />
        <div class="text-[24px] font-medium whitespace-nowrap tracking-tight" style={{ color: C.text }}>{text}</div>
        {later ? <div class={`rounded-md px-2 py-0.5 text-[14px] uppercase tracking-wider ${MONO}`} style={{ backgroundColor: C.raised, color: C.muted, borderWidth: 1, borderColor: C.line2 }}>later</div> : null}
      </div>
    </div>
  )
}

function Composer({ x, y, o, context, text, caret, tags }: { x: number; y: number; o: number; context: string; text: string; caret: boolean; tags: string[] }) {
  if (o <= 0) return null
  return (
    <div class="absolute w-[480px] rounded-2xl border shadow-2xl flex flex-col" style={{ left: x, top: y, opacity: o, y: (1 - o) * 6, borderColor: C.line2, backgroundColor: C.panel }}>
      <div class={`px-5 pt-4 text-[15px] ${MONO}`} style={{ color: C.faint }}>{context}</div>
      <div class="px-5 pt-2 pb-4 text-[22px] min-h-[64px] leading-snug" style={{ color: text ? C.text : C.faint }}>
        {text || "Add a note…"}
        {caret ? <span style={{ color: C.accent }}>▏</span> : null}
      </div>
      <div class="flex flex-wrap gap-2 px-5 pb-4">{TAGS.map((t) => <TagChip tag={t} on={tags.includes(t)} />)}</div>
      <div class="h-px" style={{ backgroundColor: C.line }} />
      <div class="flex items-center gap-2 px-5 py-3">
        <Kbd k="esc" /><div class="text-[16px]" style={{ color: C.faint }}>cancel</div>
        <div class="flex-1" />
        <div class="flex items-center gap-2 rounded-lg px-3 py-1.5 text-[16px] font-medium" style={{ backgroundColor: C.text, color: "#000" }}>Save <span class={MONO}>⏎</span></div>
      </div>
    </div>
  )
}

function Pin({ x, y, n, tag, done, o }: { x: number; y: number; n: number; tag: string; done: boolean; o: number }) {
  if (o <= 0) return null
  return (
    <div class="absolute size-9 rounded-full flex items-center justify-center text-[17px] font-semibold border-2 shadow-xl"
      style={{ left: x - 18, top: y - 18, opacity: o, scale: 0.7 + 0.3 * o, backgroundColor: done ? C.ok : "#fff", borderColor: done ? C.ok : TAG[tag], color: "#000" }}>
      {done ? <Icon name="check" size={18} color="#000" /> : `${n}`}
    </div>
  )
}

function Outline({ x, y, w, h, color, o, label, dashed }: { x: number; y: number; w: number; h: number; color: string; o: number; label?: string; dashed?: boolean }) {
  if (o <= 0) return null
  return (
    <div class="absolute" style={{ left: x, top: y, opacity: o }}>
      <div class={`absolute rounded-lg ${dashed ? "border-dashed border-2" : "border-[1.5px]"}`} style={{ left: 0, top: 0, width: w, height: h, borderColor: color, backgroundColor: `${color}14` }} />
      {label ? (
        <div class={`absolute rounded-md border px-2.5 py-1 text-[15px] whitespace-nowrap ${MONO}`}
          style={{ left: 0, top: y + h + 44 > VIDEO.y + VIDEO.h ? -38 : h + 8, backgroundColor: C.panel, borderColor: C.line2, color: C.text }}>{label}</div>
      ) : null}
    </div>
  )
}

function Cursor({ x, y, down }: { x: number; y: number; down: boolean }) {
  return (
    <div class="absolute" style={{ left: x - 4, top: y - 2 }}>
      {down ? <div class="absolute size-10 rounded-full" style={{ left: -16, top: -18, backgroundColor: "#ffffff26" }} /> : null}
      <svg class="absolute w-[30px] h-[38px]" viewBox="0 0 17 22">
        <path d="M1 1 L1 17 L5.5 13 L8.5 20 L11 19 L8 12 L14 12 Z" fill="#fff" stroke="#000" strokeWidth="1.2" strokeLinejoin="round" />
      </svg>
    </div>
  )
}

function Arrow({ x0, y0, x1, y1, p }: { x0: number; y0: number; x1: number; y1: number; p: number }) {
  if (p <= 0) return null
  const ex = x0 + (x1 - x0) * p
  const ey = y0 + (y1 - y0) * p
  const ang = Math.atan2(ey - y0, ex - x0)
  const h = 20
  const a1 = [ex - h * Math.cos(ang - 0.5), ey - h * Math.sin(ang - 0.5)]
  const a2 = [ex - h * Math.cos(ang + 0.5), ey - h * Math.sin(ang + 0.5)]
  return (
    <svg class="absolute left-0 top-0 w-[1920px] h-[1080px]" viewBox="0 0 1920 1080">
      <path d={`M${x0} ${y0} Q ${(x0 + ex) / 2} ${Math.max(y0, ey) + 50} ${ex} ${ey}`} fill="none" stroke="#ffffff" strokeWidth="3.5" strokeLinecap="round" />
      <path d={`M${a1[0]} ${a1[1]} L${ex} ${ey} L${a2[0]} ${a2[1]}`} fill="none" stroke="#ffffff" strokeWidth="3.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  )
}

// ───────────────────────── story ─────────────────────────

const PLAY = [3.2, 7.5] as const
const PAUSE_AT = 5.4
const AGENT = [25.8, 31.3] as const // the agent works through the notes, live
const BEFORE = [31.9, 33.2] as const
const ACCEPT = 34.5
const LATER = 35.8
const END = 44

const TITLE_BOX = { x: 164, y: 186, w: 664, h: 84 }
const PIN1 = [sx(720), sy(220)] as const
const BOX = { x0: sx(1265), y0: sy(610), x1: sx(1810), y1: sy(950) }
const ARROW = { x0: sx(1480), y0: sy(860), x1: sx(560), y1: sy(1040) }
const SOURCE_BOX = { x: sx(150), y: sy(1014), w: 1010 * S, h: 42 * S }
const ACCEPT_BTN = [1838, 84] as const

type Note = { n: number; tag: string; at: number; where: string; text: string; reply: string; workAt: number; replyAt: number }
const NOTES: Note[] = [
  { n: 1, tag: "timing", at: 14.3, where: "#title · 5.40s", text: "Title comes in too late, start it at 0.5 s", reply: "Title now enters at 0.5 s", workAt: 26.0, replyAt: 27.7 },
  { n: 2, tag: "motion", at: 19.1, where: "3.00–5.00s", text: "Bars grow too slowly", reply: "Bars grow in 0.6 s (was 2 s)", workAt: 27.8, replyAt: 29.7 },
  { n: 3, tag: "layout", at: 25.2, where: "box · 3 elements · sketch", text: "Too crowded, move the source under the chart", reply: "Source moved under the chart", workAt: 29.8, replyAt: 31.2 },
]
const answeredAt = (n: number) => NOTES[n - 1].replyAt

/** How far each change has landed at T; none while holding B. */
function edits(T: number): Edits {
  if (between(T, BEFORE[0], BEFORE[1])) return NONE
  return { title: ease(T, 26.3, 26.6), bars: ease(T, 28.0, 28.5), source: ease(T, 30.0, 30.9) }
}

const SLOW = [39.9, 43.4] as const
function innerTime(T: number) {
  if (T < PLAY[1]) return interpolate(T, [PLAY[0], PLAY[1]], [0, PAUSE_AT], clamp)
  if (between(T, 19.4, 20.8)) return 3 + (((T - 19.4) % 1.4) / 1.4) * 2
  if (between(T, SLOW[0], SLOW[1])) return 2.6 + (T - SLOW[0]) * 0.5
  return PAUSE_AT
}

function NotesPanel({ T }: { T: number }) {
  const accepted = lin(T, ACCEPT, ACCEPT + 0.4)
  const visible = NOTES.filter((n) => T >= n.at)
  const answered = T >= NOTES[2].replyAt + 0.3
  return (
    <div class="border-l absolute flex flex-col" style={{ left: PANEL_X, top: TOP, width: 1920 - PANEL_X, height: 1080 - TOP, backgroundColor: C.panel, borderColor: C.line }}>
      <div class="flex items-center gap-3 px-6 h-[64px]">
        <div class="text-[22px] font-semibold tracking-tight" style={{ color: C.text }}>Notes</div>
        <div class={`text-[16px] ${MONO}`} style={{ color: C.faint }}>{accepted >= 1 ? 0 : visible.length}</div>
        <div class="flex-1" />
        {answered && accepted < 1 ? (
          <div class="flex items-center gap-2 rounded-lg px-3 py-1.5 text-[16px] font-medium" style={{ backgroundColor: C.text, color: "#000", opacity: 1 - accepted }}>
            <Icon name="check" size={16} color="#000" />Accept all
          </div>
        ) : null}
      </div>
      <div class="flex gap-1 px-6 pb-4">
        {["Open", "Answered", "All"].map((tab, i) => {
          const on = answered && accepted < 1 ? i === 1 : i === 0
          return <div class="rounded-md px-3 py-1 text-[16px]" style={{ backgroundColor: on ? C.raised : "transparent", color: on ? C.text : C.faint, borderWidth: 1, borderColor: on ? C.line2 : "transparent" }}>{tab}</div>
        })}
      </div>
      <div class="h-px" style={{ backgroundColor: C.line }} />
      {visible.length === 0 || accepted >= 1 ? (
        <div class="flex flex-col items-center gap-3 pt-24 px-10" style={{ opacity: visible.length === 0 ? 1 : lin(T, ACCEPT + 0.4, ACCEPT + 0.8) }}>
          <Icon name="msg" size={30} color={C.faint} />
          <div class="text-[19px] text-center" style={{ color: C.muted }}>{visible.length === 0 ? "No notes yet" : "All caught up"}</div>
          <div class="text-[16px] text-center leading-normal" style={{ color: C.faint }}>{visible.length === 0 ? "Pause and click the video, or drag the timeline" : "The agent's changes are in scene.tsx"}</div>
        </div>
      ) : (
        <div class="flex flex-col" style={{ opacity: 1 - accepted }}>
          {visible.map((n) => {
            const enter = ease(T, n.at, n.at + 0.35)
            const replied = lin(T, n.replyAt, n.replyAt + 0.3)
            return (
              <div class="flex flex-col gap-2.5 px-6 py-5 border-b" style={{ borderColor: C.line, opacity: enter, x: (1 - enter) * 16 }}>
                <div class="flex items-center gap-2.5">
                  <div class="size-6 rounded-full flex items-center justify-center text-[13px] font-semibold" style={{ backgroundColor: replied > 0 ? C.ok : "#fff", color: "#000" }}>{replied > 0 ? <Icon name="check" size={14} color="#000" /> : `${n.n}`}</div>
                  <div class="size-2.5 rounded-full" style={{ backgroundColor: TAG[n.tag] }} />
                  <div class="text-[16px]" style={{ color: C.muted }}>{n.tag}</div>
                  <div class="flex-1" />
                  <div class={`text-[14px] ${MONO}`} style={{ color: C.faint }}>{n.where}</div>
                </div>
                <div class="text-[19px] leading-snug" style={{ color: C.text }}>{n.text}</div>
                {between(T, n.workAt, n.replyAt) ? (
                  <div class="flex items-center gap-2.5 text-[16px]" style={{ color: "#93c5fd" }}>
                    <div class="size-2 rounded-full" style={{ backgroundColor: C.accent, opacity: 0.4 + 0.6 * Math.abs(Math.sin((T - n.workAt) * 5)) }} />
                    Agent working…
                  </div>
                ) : null}
                {replied > 0 ? (
                  <div class="flex gap-2.5 rounded-lg px-3 py-2.5" style={{ backgroundColor: "#22c55e14", borderWidth: 1, borderColor: "#22c55e33", opacity: replied }}>
                    <Icon name="bolt" size={16} color={C.ok} />
                    <div class="flex-1 min-w-0 text-[16px] leading-snug" style={{ color: "#bbf7d0" }}>{n.reply}</div>
                  </div>
                ) : null}
              </div>
            )
          })}
        </div>
      )}
    </div>
  )
}

const GUIDES = [37.9, 39.9] as const

/** A small note in the accent colour, pinned next to what the agent changed. */
function ChangeChip({ x, y, text, o }: { x: number; y: number; text: string; o: number }) {
  if (o <= 0) return null
  return (
    <div class="absolute flex items-center gap-2 rounded-lg border px-3 py-1.5 text-[18px] whitespace-nowrap shadow-xl"
      style={{ left: x, top: y, opacity: o, y: (1 - o) * 6, backgroundColor: "#0b1220f0", borderColor: "#3b82f666", color: "#bfdbfe" }}>
      <Icon name="bolt" size={16} color={C.accent} />{text}
    </div>
  )
}

function Studio({ T }: { T: number }) {
  const e = edits(T)
  const it = innerTime(T)
  const tt = between(T, 26.6, 28.2) ? T - 26.6 : it // the title replays as it lands
  const bt = between(T, 28.6, 29.8) ? 3 + (T - 28.6) : it // so do the bars
  const playing = T < PLAY[1] || between(T, 19.4, 20.8) || between(T, SLOW[0], SLOW[1])
  const accepted = 1 - lin(T, ACCEPT, ACCEPT + 0.4)
  const answered = (n: number) => T >= answeredAt(n)
  const working = between(T, AGENT[0], AGENT[1])
  const k = NOTES.filter((n) => T >= n.replyAt).length
  const titleStart = 1.4 - 0.9 * e.title
  const barDur = 2 - 1.4 * e.bars

  const cur = path(T, [
    [7.0, 1100, 640], [7.4, 760, 928], [7.8, 760, 928],
    [9.0, 520, 300], [10.4, PIN1[0], PIN1[1]],
    [15.4, PIN1[0], PIN1[1]], [16.2, tx(3), 968], [17.2, tx(5), 968],
    [20.8, tx(5), 968], [21.4, BOX.x0, BOX.y0], [22.3, BOX.x1, BOX.y1],
    [22.8, ARROW.x0, ARROW.y0], [23.6, ARROW.x1, ARROW.y1],
    [31.4, 1100, 640], [34.2, ACCEPT_BTN[0], ACCEPT_BTN[1]],
    [35.8, ACCEPT_BTN[0], ACCEPT_BTN[1]], [37.4, 1000, 620],
  ])
  const down = between(T, 7.45, 7.65) || between(T, 10.45, 10.7) || between(T, 16.2, 17.25) || between(T, 21.4, 22.35) || between(T, 22.8, 23.65) || between(T, 34.25, 34.45)
  const showCursor = T >= 7 && T < 43.4 && !between(T, AGENT[0] - 0.2, 31.4)
  const range = T >= 16.2 ? lin(T, 16.2, 17.2) : 0
  const markers = life(T, 26.0, ACCEPT + 0.4)

  return (
    <div class="absolute inset-0" style={{ backgroundColor: C.bg }}>
      {/* top bar */}
      <div class="border-b absolute left-0 top-0 w-[1920px] h-[48px] flex items-center px-5 gap-3" style={{ borderColor: C.line }}>
        <div class="size-6 rounded-md flex items-center justify-center" style={{ backgroundColor: C.text }}>
          <div class="size-2.5 rounded-full" style={{ backgroundColor: "#000" }} />
        </div>
        <div class="text-[18px]" style={{ color: C.muted }}>revenue-q4</div>
        <div class="text-[18px]" style={{ color: C.line2 }}>/</div>
        <div class="text-[18px] font-medium" style={{ color: C.text }}>scene.tsx</div>
        <div class={`ml-3 text-[15px] ${MONO}`} style={{ color: C.faint }}>1920×1080 · 30fps · 8.0s</div>
        <div class="flex-1" />
        {between(T, AGENT[0], AGENT[1] + 1.5) ? (
          <div class="flex items-center gap-2 rounded-full px-3 py-1 text-[15px]" style={{ backgroundColor: working ? "#3b82f61a" : "#22c55e1a", color: working ? "#93c5fd" : "#86efac", borderWidth: 1, borderColor: working ? "#3b82f640" : "#22c55e40" }}>
            <div class="size-2 rounded-full" style={{ backgroundColor: working ? C.accent : C.ok, opacity: working ? 0.4 + 0.6 * Math.abs(Math.sin(T * 5)) : 1 }} />
            {working ? `Agent working · ${k}/3` : "3 notes answered"}
          </div>
        ) : null}
        {between(T, LATER, GUIDES[0]) ? (
          <div class="flex items-center gap-2 rounded-full px-3 py-1 text-[15px]" style={{ backgroundColor: "#f59e0b1a", color: "#fcd34d", borderWidth: 1, borderColor: "#f59e0b40" }}>
            <div class="size-2 rounded-full" style={{ backgroundColor: "#f59e0b" }} />2 warnings
          </div>
        ) : null}
        <div class="flex items-center gap-2 text-[15px]" style={{ color: C.muted }}>
          <div class="size-2 rounded-full" style={{ backgroundColor: C.ok }} />Watching
        </div>
      </div>

      {/* video */}
      <div class="absolute overflow-hidden" style={{ left: VIDEO.x, top: VIDEO.y, width: VIDEO.w, height: VIDEO.h }}>
        <div class="absolute left-0 top-0 w-[1920px] h-[1080px]" style={{ scale: S, originX: 0, originY: 0 }}>
          <Inner it={it} edits={e} tt={tt} bt={bt} />
        </div>
      </div>
      <div class="absolute rounded-sm" style={{ left: VIDEO.x - 1, top: VIDEO.y - 1, width: VIDEO.w + 2, height: VIDEO.h + 2, borderWidth: 1, borderColor: C.line2 }} />

      {/* #54 guides */}
      {between(T, GUIDES[0], GUIDES[1]) ? (
        <div class="absolute" style={{ left: VIDEO.x, top: VIDEO.y, width: VIDEO.w, height: VIDEO.h, opacity: life(T, GUIDES[0], GUIDES[1]) }}>
          <div class="absolute border border-dashed" style={{ borderColor: "#ffffff80", left: VIDEO.w * 0.05, top: VIDEO.h * 0.05, width: VIDEO.w * 0.9, height: VIDEO.h * 0.9 }} />
          {[1, 2].map((n) => <div class="absolute w-px" style={{ backgroundColor: "#ffffff40", left: (VIDEO.w * n) / 3, top: 0, height: VIDEO.h }} />)}
          {[1, 2].map((n) => <div class="absolute h-px" style={{ backgroundColor: "#ffffff40", top: (VIDEO.h * n) / 3, left: 0, width: VIDEO.w }} />)}
        </div>
      ) : null}

      {/* #51 hover */}
      <Outline {...TITLE_BOX} color={C.accent} o={life(T, 9.4, 10.6)} label="#title  div · text-8xl font-bold · 869×96" />

      {/* #44 pin, #48 tag */}
      <Pin x={PIN1[0]} y={PIN1[1]} n={1} tag="timing" done={answered(1)} o={lin(T, 10.6, 10.9) * accepted} />
      <Composer x={PIN1[0] + 26} y={PIN1[1] + 26} o={life(T, 10.7, 14.5)} context="#title · 5.40s"
        text={typed("Title comes in too late, start it at 0.5 s", T, 11.0, 13.0)} caret={T < 14.1} tags={T >= 13.6 ? ["timing"] : []} />

      {/* #45 section */}
      <Composer x={tx(3)} y={520} o={life(T, 17.3, 19.4)} context="section · 3.00–5.00s"
        text={typed("Bars grow too slowly", T, 17.5, 18.4)} caret={T < 19} tags={T >= 18.6 ? ["motion"] : []} />

      {/* #46 box, #47 arrow */}
      {T >= 21.4 && accepted > 0 ? (() => {
        const [cx, cy] = T < 22.35 ? cur : [BOX.x1, BOX.y1]
        return <div class="absolute rounded-lg border-2 border-dashed" style={{ left: BOX.x0, top: BOX.y0, width: cx - BOX.x0, height: cy - BOX.y0, borderColor: answered(3) ? C.ok : "#ffffffb3", backgroundColor: "#ffffff0a", opacity: accepted }} />
      })() : null}
      {T >= 22.8 && T < 30.4 ? <div style={{ opacity: 1 - lin(T, 29.9, 30.3) }}><Arrow {...ARROW} p={lin(T, 22.8, 23.6)} /></div> : null}
      <Pin x={BOX.x0} y={BOX.y0} n={3} tag="layout" done={answered(3)} o={lin(T, 22.35, 22.6) * accepted} />
      <Composer x={sx(520)} y={sy(380)} o={life(T, 23.7, 25.4)} context="box · 3 elements · with sketch"
        text={typed("Too crowded, move the source under the chart", T, 23.8, 24.7)} caret={T < 25} tags={T >= 24.9 ? ["layout"] : []} />

      {/* #43 the agent's changes land live; #49 flashes each one */}
      <Outline {...TITLE_BOX} color={C.accent} o={life(T, 26.3, 28.0)} />
      <ChangeChip x={TITLE_BOX.x + TITLE_BOX.w + 16} y={TITLE_BOX.y + 22} text="enters at 0.5s, was 1.4s" o={life(T, 26.6, 28.4)} />
      <Outline x={sx(150)} y={sy(510)} w={940 * S} h={460 * S} color={C.accent} o={life(T, 28.0, 29.9)} />
      <ChangeChip x={sx(160)} y={sy(440)} text="grows in 0.6s, was 2s" o={life(T, 28.2, 30.0)} />
      <Outline {...SOURCE_BOX} color={C.accent} o={life(T, 30.5, 32.0)} />
      <ChangeChip x={SOURCE_BOX.x + SOURCE_BOX.w - 220} y={SOURCE_BOX.y - 48} text="moved under the chart" o={life(T, 30.6, 32.0)} />

      {/* #49 before/after */}
      {between(T, BEFORE[0] - 0.3, BEFORE[1] + 0.4) ? (
        <div class="absolute flex justify-center" style={{ left: VIDEO.x, top: VIDEO.y + VIDEO.h - 72, width: VIDEO.w, opacity: life(T, BEFORE[0] - 0.3, BEFORE[1] + 0.4) }}>
          <div class="flex items-center gap-1 rounded-xl border p-1 backdrop-blur-xl" style={{ borderColor: "#ffffff1f", backgroundColor: "#000000b8" }}>
            {["Before", "After"].map((label) => {
              const on = (label === "Before") === between(T, BEFORE[0], BEFORE[1])
              return <div class="rounded-lg px-4 py-1.5 text-[18px] font-medium" style={{ backgroundColor: on ? C.text : "transparent", color: on ? "#000" : C.muted }}>{label}</div>
            })}
            <div class="pl-2 pr-2"><Kbd k="B" /></div>
          </div>
        </div>
      ) : null}

      {/* #50 warnings */}
      {between(T, LATER, GUIDES[0]) ? <Outline {...SOURCE_BOX} color="#f59e0b" o={life(T, LATER, GUIDES[0])} label="contrast 2.4:1 · aim for 4.5:1" /> : null}

      {/* transport */}
      <div class="absolute flex justify-center" style={{ left: 0, top: 898, width: PANEL_X }}>
        <div class="flex items-center gap-1 rounded-xl border px-2 h-[44px]" style={{ borderColor: C.line2, backgroundColor: C.panel }}>
          <div class="px-2"><Icon name="back" size={18} color={C.muted} /></div>
          <div class="size-8 rounded-lg flex items-center justify-center" style={{ backgroundColor: C.text }}>
            <Icon name={playing ? "pause" : "play"} size={16} color="#000" fill={!playing} />
          </div>
          <div class="px-2"><Icon name="fwd" size={18} color={C.muted} /></div>
          <div class="w-px h-5 mx-1" style={{ backgroundColor: C.line2 }} />
          <div class={`px-2 text-[17px] tabular-nums ${MONO}`} style={{ color: C.text }}>{`00:0${it.toFixed(2)}`}</div>
          <div class={`text-[17px] ${MONO}`} style={{ color: C.faint }}>/ 00:08.00</div>
          <div class="w-px h-5 mx-2" style={{ backgroundColor: C.line2 }} />
          <div class={`rounded-md px-2 py-0.5 text-[15px] ${MONO}`} style={{ color: between(T, SLOW[0], SLOW[1]) ? "#000" : C.muted, backgroundColor: between(T, SLOW[0], SLOW[1]) ? C.text : "transparent" }}>{between(T, SLOW[0], SLOW[1]) ? "0.5×" : "1×"}</div>
          <div class="flex items-center gap-1.5 rounded-md px-2 py-0.5" style={{ backgroundColor: between(T, 19.4, 20.8) ? "#ffffff14" : "transparent" }}>
            <Icon name="loop" size={17} color={between(T, 19.4, 20.8) ? C.text : C.muted} />
            {between(T, 19.4, 20.8) ? <div class={`text-[15px] ${MONO}`} style={{ color: C.text }}>3.0–5.0s</div> : null}
          </div>
        </div>
      </div>

      {/* timeline */}
      <div class="absolute" style={{ left: 0, top: 952, width: PANEL_X, height: 128 }}>
        {Array.from({ length: 17 }, (_, i) => i * 0.5).map((s) => (
          <div>
            <div class="absolute w-px" style={{ left: tx(s), top: s % 1 === 0 ? 4 : 12, height: s % 1 === 0 ? 14 : 6, backgroundColor: C.line2 }} />
            {s % 1 === 0 && s < 8 ? <div class={`absolute text-[13px] ${MONO}`} style={{ left: tx(s) + 5, top: 2, color: C.faint }}>{`${s}s`}</div> : null}
          </div>
        ))}
        {T >= 16.2 && accepted > 0 ? (
          <div class="absolute h-[22px] rounded-md" style={{ left: tx(3), top: 0, width: (tx(5) - tx(3)) * range, backgroundColor: answered(2) ? "#22c55e2e" : "#a855f72e", borderWidth: 1, borderColor: answered(2) ? C.ok : TAG.motion, opacity: accepted }} />
        ) : null}
        {[["Title", 0, 3, "#3b82f6"], ["Chart", 3, 6.5, "#a855f7"], ["Outro", 6.5, 8, "#f59e0b"]].map(([name, a, b, c]) => (
          <div class="absolute h-[30px] rounded-md flex items-center gap-2 px-3 overflow-hidden" style={{ left: tx(a as number) + 1, top: 30, width: tx(b as number) - tx(a as number) - 2, backgroundColor: C.raised, borderWidth: 1, borderColor: C.line2 }}>
            <div class="w-[3px] h-[14px] rounded-full" style={{ backgroundColor: c as string }} />
            <div class="text-[15px]" style={{ color: C.muted }}>{name}</div>
          </div>
        ))}
        {/* what the agent changed, on the tracks: the title's entrance and the bars' grow time */}
        {markers > 0 ? (
          <div style={{ opacity: markers }}>
            <div class={`absolute flex items-center gap-1.5 text-[13px] ${MONO}`} style={{ left: tx(titleStart) - 6, top: 38, color: "#bfdbfe" }}>
              <div class="size-3 rotate-45 rounded-[2px]" style={{ backgroundColor: C.accent }} />{`in ${titleStart.toFixed(1)}s`}
            </div>
            <div class={`absolute h-[22px] top-[34px] rounded flex items-center px-2 text-[13px] ${MONO}`} style={{ left: tx(3) + 70, width: tx(3 + barDur) - tx(3), backgroundColor: "#3b82f640", color: "#bfdbfe" }}>{`grow ${barDur.toFixed(1)}s`}</div>
          </div>
        ) : null}
        {/* notes lane */}
        {T >= NOTES[0].at && accepted > 0 ? <div class="absolute size-3 rounded-full" style={{ left: tx(PAUSE_AT) - 14, top: 72, backgroundColor: answered(1) ? C.ok : TAG.timing, opacity: accepted }} /> : null}
        {T >= NOTES[2].at && accepted > 0 ? <div class="absolute size-3 rounded-full" style={{ left: tx(PAUSE_AT) + 4, top: 72, backgroundColor: answered(3) ? C.ok : TAG.layout, opacity: accepted }} /> : null}
        {between(T, LATER, GUIDES[0]) ? [2.1, 7.2].map((w) => <div class="absolute size-3 rotate-45 rounded-[2px]" style={{ left: tx(w), top: 72, backgroundColor: "#f59e0b", opacity: life(T, LATER, GUIDES[0]) }} />) : null}
        <div class={`absolute text-[13px] ${MONO}`} style={{ left: TL.x, top: 92, color: C.faint }}>notes</div>
        {/* playhead */}
        <div class="absolute w-px" style={{ left: tx(it), top: 0, height: 90, backgroundColor: C.text }} />
        <div class="absolute size-2.5 rounded-full" style={{ left: tx(it) - 4.5, top: -3, backgroundColor: C.text }} />
      </div>

      <NotesPanel T={T} />

      {/* explanations */}
      <Toast T={T} a={3.4} b={7.4} issue="Studio" text="Play the video, pause where something's off" />
      <Toast T={T} a={9.2} b={10.5} issue="#51" text="Hover to inspect an element" later />
      <Toast T={T} a={10.6} b={15.4} issue="#44 #48" text="Click to pin a note, tag it" />
      <Toast T={T} a={15.6} b={20.8} issue="#45" text="Drag the timeline for a section, loop it" />
      <Toast T={T} a={21} b={25.4} issue="#46 #47" text="Drag a box, sketch an arrow" later />
      <Toast T={T} a={AGENT[0]} b={AGENT[1]} issue="#43" text="Your agent works through the notes, live" />
      <Toast T={T} a={31.4} b={33.4} issue="#49" text="Hold B to compare with before" />
      <Toast T={T} a={33.5} b={35.7} issue="#43 #44" text="Accept the answers, or reopen" />
      <Toast T={T} a={LATER} b={GUIDES[0]} issue="#50" text="check warnings in Studio" later />
      <Toast T={T} a={GUIDES[0]} b={GUIDES[1]} issue="#54" text="Safe-area and thirds guides" later />
      <Toast T={T} a={SLOW[0]} b={SLOW[1]} issue="#53" text="Slow motion" later />

      {showCursor ? <Cursor x={cur[0]} y={cur[1]} down={down} /> : null}
    </div>
  )
}

// ───────────────────────── intro, outro ─────────────────────────

function Grid({ o }: { o: number }) {
  return (
    <div class="absolute inset-0" style={{ opacity: o }}>
      {Array.from({ length: 21 }, (_, i) => <div class="absolute w-px h-[1080px] top-0" style={{ left: i * 96, backgroundColor: "#ffffff0d" }} />)}
      {Array.from({ length: 12 }, (_, i) => <div class="absolute h-px w-[1920px] left-0" style={{ top: i * 96, backgroundColor: "#ffffff0d" }} />)}
      <div class="absolute inset-0 bg-radial from-transparent to-black to-70%" />
    </div>
  )
}

function Intro({ T }: { T: number }) {
  const o = 1 - lin(T, 2.7, 3.2)
  const p = spring({ t: T, delay: 0.1, config: { damping: 16 } })
  return (
    <div class="absolute inset-0 bg-black" style={{ opacity: o }}>
      <Grid o={1} />
      <div class="absolute inset-0 flex flex-col items-center justify-center gap-6">
        <div class={`rounded-full border px-4 py-1.5 text-[17px] ${MONO}`} style={{ borderColor: C.line2, color: C.muted, opacity: lin(T, 0.1, 0.5) }}>GVE Studio · concept</div>
        <div class="text-[136px] font-semibold tracking-tighter leading-none" style={{ color: C.text, opacity: p, y: (1 - p) * 20 }}>Studio notes</div>
        <div class="text-[34px] tracking-tight" style={{ color: C.muted, opacity: lin(T, 0.6, 1.1) }}>Point at what's wrong. Your agent fixes it.</div>
        <div class="text-[19px] mt-4" style={{ color: C.faint, opacity: lin(T, 1.0, 1.5) }}>A preview of planned issues. Nothing here is built yet.</div>
      </div>
    </div>
  )
}

const ROWS: [string, string, boolean][] = [
  ["#43", "check lists notes; notes come back answered", true],
  ["#44", "Click to pin a note on an element", true],
  ["#45", "Frame or section notes on the timeline, loop it", true],
  ["#49", "See what changed on reload, hold B for before", true],
  ["#46", "Notes on an area (drag a box)", false],
  ["#47", "Arrows and freehand sketches", false],
  ["#48", "Tags: timing, motion, text, layout, color, audio", false],
  ["#50", "check warnings in Studio", false],
  ["#51", "Hover to inspect", false],
  ["#52", "Click to open the JSX line", false],
  ["#53", "Slow motion", false],
  ["#54", "Safe-area and thirds guides", false],
]

function Outro() {
  const t = useTime()
  return (
    <div class="absolute inset-0 bg-black" style={{ opacity: lin(t, 0, 0.5) }}>
      <Grid o={0.6} />
      <div class="absolute inset-0 flex flex-col justify-center px-[200px] gap-12">
        <div class="flex flex-col gap-3">
          <div class={`text-[17px] ${MONO}`} style={{ color: C.faint }}>github.com · 12 issues</div>
          <div class="text-[76px] font-semibold tracking-tighter leading-none" style={{ color: C.text }}>Studio notes, planned</div>
        </div>
        <div class="flex gap-16 items-start">
          {[true, false].map((now) => (
            <div class="flex flex-col w-[720px] rounded-2xl border overflow-hidden" style={{ borderColor: C.line2, backgroundColor: C.panel }}>
              <div class="border-b flex items-center gap-3 px-6 h-[56px]" style={{ borderColor: C.line }}>
                <div class="size-2.5 rounded-full" style={{ backgroundColor: now ? C.accent : C.faint }} />
                <div class="text-[20px] font-medium" style={{ color: C.text }}>{now ? "This week" : "Later"}</div>
                <div class="flex-1" />
                <div class={`text-[15px] ${MONO}`} style={{ color: C.faint }}>{now ? "W52 · p1" : "backlog · p2"}</div>
              </div>
              {ROWS.filter((r) => r[2] === now).map(([n, text], i, all) => (
                <div class={`flex items-center gap-5 px-6 h-[50px] ${i < all.length - 1 ? "border-b" : ""}`} style={{ opacity: lin(t, 0.4 + i * 0.1, 0.7 + i * 0.1), borderColor: C.line }}>
                  <div class={`w-[52px] text-[16px] ${MONO}`} style={{ color: C.faint }}>{n}</div>
                  <div class="flex-1 min-w-0 text-[19px]" style={{ color: C.text }}>{text}</div>
                </div>
              ))}
            </div>
          ))}
        </div>
      </div>
    </div>
  )
}

export default function Video() {
  const T = useTime()
  return (
    <div class="size-full bg-black font-[Geist]">
      {T >= 2.7 && T < END + 0.5 ? <Studio T={T} /> : null}
      {T < 3.2 ? <Intro T={T} /> : null}
      <Sequence from={END} duration={meta.duration - END} name="Outro"><Outro /></Sequence>
    </div>
  )
}
