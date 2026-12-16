// Perspective: a card (rounded corners, border, shadow, image, text) turned with rotate-y under
// perspective, a rotate-x floor with a grid, a card flipped past 90° whose back face shows
// (backface-hidden), a cube of nested transform-3d faces, and a glass card (backdrop-blur)
// turned over stripes. Below: rotate-z after rotate-y under perspective, after a non-uniform
// scale (a sheared parallelogram) and added to rotate (90° in all), and hard and inset shadows
// on a card brought toward the viewer.
export const meta = { width: 640, height: 580, fps: 30, duration: 1 };

const STRIPES = ["bg-rose-500", "bg-amber-300", "bg-sky-500", "bg-slate-900", "bg-emerald-400", "bg-white"];

export default function Perspective() {
  return (
    <div class="relative size-full overflow-hidden bg-slate-200">
      <div class="absolute left-6 top-5 h-[180px] w-[190px] perspective-[800px]">
        <div class="size-full rotate-y-[35deg] rounded-2xl border-4 border-indigo-600 bg-white p-3 shadow-xl">
          <img src="assets/photo.jpg" class="h-20 w-full rounded-lg object-cover" />
          <p class="mt-2 text-[20px] font-bold text-slate-900">Perspective</p>
          <p class="text-[13px] text-slate-600">rotate-y-[35deg]</p>
        </div>
      </div>
      <div class="absolute left-[236px] top-5 h-[180px] w-[180px] perspective-[500px]">
        <div class="grid size-full rotate-x-[50deg] grid-cols-6 grid-rows-6 gap-1 rounded-md bg-emerald-800 p-1">
          {Array.from({ length: 36 }, (_, i) => (
            <div class={(i + Math.floor(i / 6)) % 2 ? "bg-emerald-300" : "bg-emerald-500"} />
          ))}
        </div>
      </div>
      <div class="absolute left-[446px] top-5 h-[180px] w-[170px] perspective-[800px]">
        <div class="relative size-full rotate-y-[130deg] transform-3d">
          <div class="absolute inset-0 flex items-center justify-center rounded-xl bg-rose-500 backface-hidden">
            <p class="text-[28px] font-bold text-white">FRONT</p>
          </div>
          <div class="absolute inset-0 flex items-center justify-center rounded-xl border-4 border-sky-900 bg-sky-600 rotate-y-180 backface-hidden">
            <p class="text-[28px] font-bold text-white">BACK</p>
          </div>
        </div>
      </div>
      <div class="absolute left-14 top-[236px] size-[120px] perspective-[600px]">
        <div class="relative size-full -rotate-x-[25deg] rotate-y-[35deg] transform-3d">
          <div class="absolute inset-0 flex items-center justify-center bg-amber-400 backface-hidden">
            <p class="text-[22px] font-bold text-amber-950">1</p>
          </div>
          <div class="absolute inset-y-0 left-full w-full origin-left rotate-y-90 bg-orange-500 backface-hidden">
            <p class="p-2 text-[22px] font-bold text-white">2</p>
          </div>
          <div class="absolute inset-x-0 bottom-full h-full origin-bottom rotate-x-90 bg-yellow-200 backface-hidden">
            <p class="p-2 text-[22px] font-bold text-amber-900">3</p>
          </div>
          <div class="absolute inset-y-0 right-full w-full origin-right -rotate-y-90 bg-red-700 backface-hidden" />
        </div>
      </div>
      <div class="absolute left-[260px] top-[212px] flex h-[170px] w-[360px]">
        {Array.from({ length: 18 }, (_, i) => (
          <div class={`h-full w-5 ${STRIPES[i % STRIPES.length]}`} />
        ))}
      </div>
      <div class="absolute left-[300px] top-[232px] h-[130px] w-[280px] perspective-[600px]">
        <div class="size-full -rotate-y-[30deg] rounded-2xl border border-white/40 bg-white/20 p-4 backdrop-blur-md">
          <p class="text-[24px] font-bold text-slate-900">Glass, turned</p>
        </div>
      </div>
      <div class="absolute left-6 top-[412px] size-[130px] perspective-[400px]">
        <div class="absolute left-[25px] top-[25px] flex size-20 items-start justify-center rounded-md bg-teal-500 rotate-y-60 rotate-z-90">
          <div class="mt-1 h-3 w-14 rounded-sm bg-teal-950" />
        </div>
      </div>
      <div class="absolute left-[200px] top-[446px] h-16 w-12 bg-amber-500 scale-x-200 rotate-z-45">
        <div class="h-3 w-full bg-amber-900" />
      </div>
      <div class="absolute left-[310px] top-[440px] size-20 bg-indigo-500 rotate-45 rotate-z-45">
        <div class="h-4 w-full bg-indigo-950" />
      </div>
      <div class="absolute left-[402px] top-[402px] h-[150px] w-[230px] perspective-[300px]">
        <div class="absolute left-[75px] top-[45px] h-[60px] w-[80px] rounded-md bg-white rotate-y-[40deg] translate-z-[180px] shadow-[6px_6px_0_#000,inset_0_0_0_4px_#f43f5e]" />
      </div>
    </div>
  );
}
