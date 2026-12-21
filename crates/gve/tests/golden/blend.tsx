// Blend modes: a screen-blended gradient sweeping over a card with text and swatches (frozen
// mid-sweep), a multiply tint over a photo, and a multiply group of overlapping circles at
// 80% opacity over stripes: the circles overlap normally inside it, and it blends once.
export const meta = { width: 480, height: 270, fps: 30, duration: 1 };

const STRIPES = ["bg-white", "bg-amber-300", "bg-sky-400", "bg-rose-400"];

export default function Blend() {
  return (
    <div class="relative size-full bg-slate-900">
      <div class="absolute left-4 top-4 h-32 w-[260px] overflow-hidden rounded-2xl bg-indigo-700 p-5">
        <p class="text-[28px] font-bold text-white">Highlight</p>
        <div class="mt-3 flex gap-2">
          <div class="size-8 rounded-full bg-rose-500" />
          <div class="size-8 rounded-full bg-amber-400" />
          <div class="size-8 rounded-full bg-emerald-500" />
        </div>
        <div class="absolute inset-y-0 left-[70px] w-[120px] bg-linear-to-r from-transparent via-sky-400 to-transparent mix-blend-screen" />
      </div>
      <div class="absolute left-[290px] top-4 h-32 w-[174px] overflow-hidden rounded-2xl">
        <img src="assets/photo.jpg" class="size-full object-cover" />
        <div class="absolute inset-0 bg-linear-to-b from-white to-amber-700 mix-blend-multiply" />
      </div>
      <div class="absolute bottom-4 left-4 right-4 top-[160px] flex">
        {Array.from({ length: 16 }, (_, i) => (
          <div class={`h-full flex-1 ${STRIPES[i % STRIPES.length]}`} />
        ))}
      </div>
      <div class="absolute left-[150px] top-[150px] h-28 w-44 opacity-80 mix-blend-multiply">
        <div class="absolute left-0 top-0 size-20 rounded-full bg-cyan-400" />
        <div class="absolute left-12 top-0 size-20 rounded-full bg-fuchsia-400" />
        <div class="absolute left-24 top-6 size-20 rounded-full bg-yellow-300" />
      </div>
    </div>
  );
}
