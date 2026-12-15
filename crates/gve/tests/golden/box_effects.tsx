// Gradients on non-square boxes (corner keyword and explicit angle), borders, radii, shadows,
// opacity and overflow clipping (rectangular: GPUI content masks ignore rounded corners).
export const meta = { width: 320, height: 180, fps: 30, duration: 1 };

export default function BoxEffects() {
  return (
    <div class="flex size-full flex-col gap-3 bg-slate-200 p-3">
      <div class="h-10 rounded-lg bg-linear-to-br from-black to-white" />
      <div class="h-10 rounded-lg bg-linear-[135deg] from-black to-white" />
      <div class="flex items-center gap-3">
        <div class="size-14 rounded-2xl border-4 border-white bg-linear-to-r from-sky-500 to-indigo-600 shadow-lg" />
        <div class="size-14 rounded-full bg-emerald-500 opacity-50" />
        <div class="size-14 overflow-hidden bg-white">
          <div class="h-7 w-20 bg-orange-500" />
        </div>
        <div class="h-14 w-20 border-2 border-dashed border-slate-500 bg-linear-to-b from-transparent to-rose-500" />
      </div>
    </div>
  );
}
