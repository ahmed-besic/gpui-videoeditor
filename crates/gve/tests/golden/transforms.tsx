// Transforms: a rotated card (border, shadow, image, text), nested rotation about a corner,
// scaled text, translate-only slides with text (one inside overflow-hidden, moved past its
// original box by a percentage), and a letter-spaced heading.
export const meta = { width: 400, height: 240, fps: 30, duration: 1 };

export default function Transforms() {
  return (
    <div class="relative size-full bg-slate-100">
      <h1 class="absolute left-4 top-2 text-[20px] font-bold uppercase tracking-widest text-slate-900">
        Spaced heading
      </h1>
      <div class="absolute left-8 top-14 w-40 rotate-12 rounded-xl border-4 border-indigo-600 bg-white p-2 shadow-lg">
        <img src="assets/photo.jpg" class="h-14 w-full rounded-md object-cover" />
        <p class="mt-1 text-[13px] font-semibold text-slate-800">Rotated card</p>
      </div>
      <div class="absolute left-[236px] top-12 size-24 rotate-45 rounded-lg bg-rose-500">
        <div class="absolute left-6 top-6 size-12 origin-top-left rotate-45 bg-amber-300" />
      </div>
      <p class="absolute left-[228px] top-[176px] origin-left scale-150 text-[14px] text-emerald-700">
        Scaled text
      </p>
      <div class="absolute right-1 top-2 w-24 translate-y-[150%]">
        <div class="overflow-hidden rounded bg-violet-200 px-1 text-[12px] text-violet-900">Clipped, slid down</div>
      </div>
      <div class="absolute bottom-3 left-4 translate-x-1/2 -translate-y-[3.5px] rounded bg-sky-600 px-2 text-[13px] text-white">
        Slid right
      </div>
    </div>
  );
}
