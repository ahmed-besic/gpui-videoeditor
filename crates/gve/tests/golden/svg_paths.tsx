// SVG as GPU paths (#82), each case one the path route once got wrong against the raster:
// object-cover crops a wide SVG to its 60px box (white right of it); element opacity fades the
// SVG as one layer (no black through the white disc); gradients between stops that change both
// color and opacity interpolate straight, as resvg does; a clip around two shapes that overlap at
// its edge clips them as one layer (no grey ring). Then an even-odd ring, round-capped mitered
// strokes, a hairline, a clip under nested transforms, clips around shapes that don't overlap at
// the clip's edge (drawn as paths), and a contained SVG whose box starts half a pixel down (it
// snaps to the same row as the raster).
export const meta = { width: 440, height: 350, fps: 30, duration: 1 };

export default function SvgPaths() {
  return (
    <div class="flex size-full flex-wrap content-start gap-2 bg-white p-2">
      <div class="w-[100px]">
        <img src="assets/wide.svg" class="size-[60px] object-cover" />
      </div>
      <svg class="size-[100px] opacity-50" viewBox="0 0 100 100">
        <rect width="100" height="100" fill="black" />
        <circle cx="50" cy="50" r="40" fill="white" />
      </svg>
      <svg class="size-[100px]" viewBox="0 0 100 100">
        <defs>
          <radialGradient id="glow">
            <stop offset="0" stopColor="#ff0000" />
            <stop offset="1" stopColor="#000000" stopOpacity="0" />
          </radialGradient>
        </defs>
        <rect width="100" height="100" fill="url(#glow)" />
      </svg>
      <svg class="size-[100px]" viewBox="0 0 100 100">
        <defs>
          <linearGradient id="three">
            <stop offset="0" stopColor="#ff0000" />
            <stop offset="0.5" stopColor="#0000ff" stopOpacity="0" />
            <stop offset="1" stopColor="#00ff00" />
          </linearGradient>
          <linearGradient id="two">
            <stop offset="0" stopColor="#ff0000" />
            <stop offset="1" stopColor="#0000ff" stopOpacity="0" />
          </linearGradient>
        </defs>
        <rect width="100" height="50" fill="url(#three)" />
        <rect y="50" width="100" height="50" fill="url(#two)" />
      </svg>
      <svg class="size-[100px]" viewBox="0 0 100 100">
        <defs>
          <clipPath id="c">
            <circle cx="50" cy="50" r="30.3" />
          </clipPath>
        </defs>
        <g clipPath="url(#c)">
          <rect width="100" height="100" fill="black" />
          <rect width="100" height="100" fill="white" />
        </g>
      </svg>
      <svg class="size-[100px]" viewBox="0 0 100 100">
        <path fillRule="evenodd" fill="#0ea5e9" d="M10 10h80v80h-80z M30 30h40v40h-40z" />
        <path d="M15 85 L50 60 L85 85" fill="none" stroke="#111" strokeWidth="8" strokeLinejoin="miter" strokeMiterlimit="10" strokeLinecap="round" />
        <path d="M5 5 L95 50" stroke="#111" strokeWidth="0.4" />
      </svg>
      <svg class="size-[100px]" viewBox="0 0 100 100">
        <defs>
          <clipPath id="d" clipPathUnits="objectBoundingBox">
            <circle cx="0.5" cy="0.5" r="0.5" />
          </clipPath>
        </defs>
        <g transform="translate(50 50) rotate(30)">
          <g transform="scale(1.5 0.8)">
            <rect x="-25" y="-25" width="50" height="50" fill="#7c3aed" clipPath="url(#d)" />
          </g>
        </g>
      </svg>
      <svg class="size-[100px]" viewBox="0 0 100 100">
        <defs>
          <clipPath id="e">
            <circle cx="50" cy="50" r="40.3" />
          </clipPath>
        </defs>
        <g clipPath="url(#e)">
          <rect width="47" height="100" fill="#e11d48" />
          <rect x="53" width="47" height="100" fill="#2563eb" />
        </g>
      </svg>
      <svg class="size-[100px]" viewBox="0 0 100 100">
        <defs>
          <clipPath id="f">
            <rect width="61.5" height="100" />
          </clipPath>
        </defs>
        <g clipPath="url(#f)">
          <circle cx="45" cy="50" r="32" fill="none" stroke="#0f172a" strokeWidth="10" />
          <circle cx="45" cy="50" r="12" fill="#f472b6" />
        </g>
      </svg>
      <div class="size-[100px] bg-slate-200">
        <img src="assets/wide.svg" class="size-[100px] object-contain object-left" />
      </div>
    </div>
  );
}
