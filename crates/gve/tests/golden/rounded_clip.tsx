// overflow-hidden clips to the element's own rounded box, whatever reaches its corners (#141).
export const meta = { width: 800, height: 640, fps: 30, duration: 1 }

const card = "relative w-40 h-28 overflow-hidden bg-white"
const Half = ({ class: color = "bg-rose-500" }) => <div class={`absolute left-0 top-0 h-full w-1/2 ${color}`} />

export default function RoundedClip() {
  return (
    <div class="size-full grid grid-cols-4 gap-8 p-8 bg-blue-700">
      {/* per-corner radii, children that stick out */}
      <div class={`${card} rounded-tl-[60px] rounded-br-[30px]`}>
        <div class="absolute -left-10 -top-10 w-32 h-60 bg-rose-500" />
        <div class="absolute -right-5 -bottom-5 size-20 bg-emerald-500" />
      </div>
      {/* inside a translucent border; the shadow isn't clipped */}
      <div class={`${card} rounded-3xl border-8 border-white/40 shadow-2xl`}><div class="absolute inset-0 bg-amber-400" /></div>
      {/* a clip in a clip, and a bar thinner than the radius */}
      <div class={`${card} rounded-[40px] p-3`}>
        <div class="relative size-full rounded-[28px] overflow-hidden bg-slate-300"><Half class="bg-violet-600" /></div>
        <div class="absolute left-0 bottom-0 h-3 w-full bg-gradient-to-r from-rose-500 to-amber-300" />
      </div>
      {/* scaled, and with a rotated child */}
      <div class={`${card} rounded-[40px]`} style={{ scaleX: 1.1, scaleY: 0.8 }}>
        <div class="absolute -left-6 top-4 w-60 h-10 bg-rose-500 -rotate-[30deg]" />
      </div>

      {/* in and around an opacity layer, and a blur */}
      <div class={`${card} rounded-3xl opacity-50`}>
        <Half />
        <div class="absolute left-0 bottom-0 w-32 h-14 bg-black opacity-50"><div class="size-8 bg-white" /></div>
      </div>
      <div class={`${card} rounded-3xl blur-[2px]`}><div class="absolute -left-4 -top-4 size-20 rounded-full bg-rose-500 blur-md" /></div>
      {/* a blend mode and a backdrop blur still see what's behind the clip */}
      <div class={`${card} rounded-3xl bg-yellow-300`}>
        <Half />
        <div class="absolute inset-x-0 bottom-0 h-14 bg-cyan-300 mix-blend-multiply" />
      </div>
      <div class="relative">
        <div class="absolute left-0 top-10 w-40 h-4 bg-white" />
        <div class={`${card} rounded-3xl bg-black/20`}><Half class="bg-white/20 backdrop-blur-sm" /></div>
      </div>

      {/* images, text and SVGs */}
      <div class="size-28 rounded-full overflow-hidden border-4 border-emerald-400"><img src="assets/photo.jpg" class="size-full object-cover" /></div>
      <div class={`${card} rounded-3xl`}><img src="assets/photo.jpg" class="size-full object-cover scale-125" /></div>
      <div class={`${card} rounded-[48px]`}>
        <div class="absolute -left-2 -top-5 text-[80px] leading-[80px] font-bold text-slate-900">Text</div>
        <svg viewBox="0 0 10 10" class="absolute right-0 bottom-0 size-16"><path d="M0 10 L10 0 L10 10 Z" fill="#f43f5e" /></svg>
      </div>
      {/* a gradient background stays smooth under what's clipped */}
      <div class={`${card} rounded-[40px] bg-gradient-to-r from-amber-300 to-rose-500`}><div class="absolute right-0 bottom-0 size-12 bg-black" /></div>

      {/* a rotated element still clips to a rectangle (#1) */}
      <div class={`${card} rounded-[40px] rotate-6`}><Half /></div>
      {/* the issue's pill */}
      <div class="relative w-40 h-10 rounded-full overflow-hidden bg-white"><Half class="bg-yellow-300" /></div>
      {/* a blend mode in two clips is cut by both, and still sees what's behind them */}
      <div class="relative size-28 rounded-full overflow-hidden bg-yellow-300">
        <div class="relative w-full h-16 rounded-lg overflow-hidden"><Half /><div class="absolute inset-0 bg-cyan-300 mix-blend-multiply" /></div>
      </div>
    </div>
  )
}
