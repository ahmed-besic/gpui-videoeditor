// Multi-stop and radial gradients, and per-corner radii. The absolutely placed boxes are sampled
// by `gradients_and_corner_radii_paint_like_css`; keep their geometry.
export const meta = { width: 320, height: 200, fps: 30, duration: 1 };

export default function Gradients() {
  return (
    <div class="relative size-full bg-white">
      <div class="absolute left-[10px] top-[10px] h-[20px] w-[300px] bg-linear-to-r/srgb from-[#ff0000] via-[#00ff00] to-[#0000ff]" />
      <div class="absolute left-[10px] top-[40px] h-[100px] w-[200px] bg-radial-[at_25%_25%] from-[#ffffff] to-[#000000]" />
      <div class="absolute left-[220px] top-[40px] h-[20px] w-[90px] bg-linear-to-r/srgb from-transparent via-[#ff0000] to-transparent" />
      <div class="absolute left-[220px] top-[70px] size-[60px] bg-[#000000]" style={{ borderRadius: "30px 0 0 0" }} />
      <div class="absolute bottom-[10px] left-[10px] flex gap-3">
        <div class="size-12 rounded-full bg-slate-900 bg-radial from-sky-400 via-indigo-500/40 to-transparent" />
        <div class="h-12 w-20 rounded-t-2xl rounded-br-[4px] bg-linear-to-r from-rose-500 via-amber-300 to-sky-500" />
        <div class="h-12 w-20 rounded-xl bg-linear-[to_bottom_right,#0ea5e9,#6366f1_50%,#f43f5e_50%,#f59e0b]" />
        <div class="h-12 w-20 bg-[radial-gradient(at_100%_0%,#facc15,#f97316_40%,#7c3aed)]" style={{ borderRadius: "16px 4px" }} />
      </div>
    </div>
  );
}
