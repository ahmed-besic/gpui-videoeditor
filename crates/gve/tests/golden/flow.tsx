// Block flow details: collapsed sibling margins, inline-level boxes, block spans in text,
// non-breaking spaces, currentColor SVG icons, viewBox-only SVG and a percentage height
// against an auto-height parent.
export const meta = { width: 320, height: 180, fps: 30, duration: 1 };

export default function Flow() {
  return (
    <div class="flex size-full gap-3 bg-white p-3 text-[12px] leading-tight text-slate-800">
      <div class="w-36 bg-slate-100">
        <div class="mb-4 h-3 bg-sky-500" />
        <div class="mt-2 mb-1 h-3 bg-sky-600" />
        <div class="mt-3 h-3 bg-sky-700" />
        <span class="mt-2 inline-flex items-center gap-1 rounded-full bg-emerald-600 px-2 py-0.5 text-white">
          <svg class="size-3" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="3">
            <path d="M5 12l5 5L20 7" />
          </svg>
          badge
        </span>
        <p class="mt-2">
          a{"\u00a0\u00a0\u00a0"}b <span class="block text-rose-600">block span</span> after
        </p>
      </div>
      <div class="w-36">
        <svg class="text-violet-600" viewBox="0 0 40 10" fill="currentColor">
          <rect width="40" height="10" rx="5" />
        </svg>
        <div class="mt-2 bg-amber-100">
          <img src="assets/badge.png" class="h-full" />
        </div>
      </div>
    </div>
  );
}
