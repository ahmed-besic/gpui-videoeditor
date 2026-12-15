// Block flow, one rich text block with span runs, a flex row and a grid.
export const meta = { width: 320, height: 180, fps: 30, duration: 1 };

export default function LayoutText() {
  return (
    <div class="size-full bg-white p-3 text-[13px] leading-snug text-slate-900">
      <h1 class="text-xl font-bold">Layout &amp; text</h1>
      <p class="mt-1">
        Plain, <b>bold</b>, <i>italic</i>, <span class="text-rose-600">rose</span>,{" "}
        <span class="underline">underlined</span>, <span class="text-slate-400 line-through">struck</span> and{" "}
        <span class="bg-yellow-200">highlighted</span> words wrap in one block of text.
      </p>
      <div class="mt-2 flex items-center gap-2">
        <div class="size-6 rounded bg-sky-500" />
        <span class="rounded bg-emerald-100 px-1.5 text-emerald-800">flex item</span>
        <div class="h-2 flex-1 rounded-full bg-slate-300" />
        <p>end</p>
      </div>
      <div class="mt-2 grid grid-cols-3 gap-1 text-center text-[11px] text-white">
        <div class="bg-indigo-500 py-1">one</div>
        <div class="bg-indigo-600 py-1">two</div>
        <div class="bg-indigo-700 py-1">three</div>
      </div>
    </div>
  );
}
