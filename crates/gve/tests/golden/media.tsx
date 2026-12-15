// Images (JPG, 16-bit PNG with alpha, SVG file) with object-fit, natural and max-width sizing,
// and inline SVG with text.
export const meta = { width: 320, height: 180, fps: 30, duration: 1 };

export default function Media() {
  return (
    <div class="flex size-full flex-wrap items-start gap-3 bg-slate-100 p-3">
      <img src="assets/photo.jpg" class="size-24 rounded-xl object-cover" />
      <img src="assets/photo.jpg" class="size-24 border-2 border-slate-900 bg-slate-300 object-contain" />
      <img src="assets/badge.png" />
      <img src="assets/logo.svg" class="w-24" />
      <svg class="h-16 w-28" viewBox="0 0 120 60">
        <defs>
          <linearGradient id="g" x1="0" x2="1">
            <stop offset="0" stopColor="#f43f5e" />
            <stop offset="1" stopColor="#8b5cf6" />
          </linearGradient>
        </defs>
        <rect width="120" height="60" rx="12" fill="url(#g)" />
        <text x="60" y="38" fontSize="20" textAnchor="middle" fill="white">inline</text>
      </svg>
      <div class="w-16 bg-white p-1">
        <img src="assets/photo.jpg" />
      </div>
    </div>
  );
}
