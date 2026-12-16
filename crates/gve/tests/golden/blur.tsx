// Blur: a glass card (backdrop-blur-xl) over stripes, a rotated glass card, elements blurred
// with blur-sm and blur-xl, text shadows over a bright image, blur inside a translated
// parent, a glass card that is blurred too (as in a blur-in entrance), and a blurred box
// running past the frame's corner, which stays solid at the frame's edges.
export const meta = { width: 480, height: 340, fps: 30, duration: 1 };

const STRIPES = ["bg-rose-500", "bg-amber-300", "bg-sky-500", "bg-slate-900", "bg-emerald-400", "bg-white"];

export default function Blur() {
  return (
    <div class="relative size-full overflow-hidden bg-white">
      <div class="absolute inset-0 flex">
        {Array.from({ length: 24 }, (_, i) => (
          <div class={`h-full w-5 ${STRIPES[i % STRIPES.length]}`} />
        ))}
      </div>
      <p class="absolute left-[184px] top-[118px] text-[48px] font-bold text-black">BUSY</p>
      <div class="absolute left-4 top-4 h-24 w-52 rounded-2xl border border-white/20 bg-white/10 p-4 backdrop-blur-xl">
        <p class="text-[18px] font-semibold text-white">Glass card</p>
      </div>
      <div class="absolute left-[300px] top-4 h-20 w-36 rotate-12 rounded-xl bg-white/20 backdrop-blur-md" />
      <div class="absolute left-6 top-[140px] flex size-14 items-center justify-center rounded-full bg-fuchsia-600 blur-sm">
        <p class="text-[20px] font-bold text-white">sm</p>
      </div>
      <div class="absolute left-[104px] top-[140px] flex size-14 items-center justify-center rounded-full bg-emerald-600 blur-xl">
        <p class="text-[20px] font-bold text-white">xl</p>
      </div>
      <div class="absolute left-[300px] top-[150px] h-[90px] w-40 overflow-hidden rounded-lg bg-amber-100">
        <img src="assets/photo.jpg" class="size-full object-cover opacity-60" />
        <p class="absolute left-3 top-2 text-[22px] font-bold text-white text-shadow-[0_2px_6px_rgb(0_0_0/0.9)]">Caption</p>
        <p class="absolute bottom-2 left-3 text-[18px] font-semibold text-white text-shadow-lg">Subtle shadow</p>
      </div>
      <div class="absolute left-4 top-[210px] translate-x-6 translate-y-2">
        <div class="flex h-12 w-56 items-center gap-3 rounded-lg bg-white/20 px-3 backdrop-blur-sm">
          <div class="size-6 rounded-full bg-sky-600 blur-xs" />
          <p class="text-[14px] font-semibold text-slate-900">In a moved parent</p>
        </div>
      </div>
      <div class="absolute left-4 top-[286px] flex h-12 w-52 items-center rounded-xl bg-white/10 px-4 backdrop-blur-xl blur-[2px]">
        <p class="text-[16px] font-semibold text-white">Blurred glass</p>
      </div>
      <div class="absolute -bottom-10 -right-10 h-24 w-56 bg-sky-500 blur-xl" />
    </div>
  );
}
