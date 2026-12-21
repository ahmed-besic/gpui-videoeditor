// SVG bench (#81), variant (a): every shape is static SVG markup, moved by CSS transforms and
// clipped by overflow-hidden boxes. After the first frame each SVG is a cache hit: nothing is
// parsed or rasterized again. rewritten.tsx draws the same picture as one SVG rewritten per frame.

import { useTime } from "gve";
import { BAND, Background, Band, FACES, Face, LOGO, Logo, PANELS, PanelBody, R, bandAt, faceAt, meta, panelAt, revealAt } from "./glass";

export { meta };

const box = (w: number, h: number) => ({ width: w, height: h, viewBox: `0 0 ${w} ${h}` });

export default function Transformed() {
  const t = useTime();
  return (
    <div class="relative size-full">
      <svg class="absolute inset-0" {...box(meta.width, meta.height)}>
        <Background />
      </svg>
      {PANELS.map((p, i) => {
        const at = panelAt(i, t);
        return (
          <div class="absolute" style={{ left: p.x, top: p.y, width: p.w, height: p.h, x: at.x - p.x, y: at.y - p.y }}>
            <svg class="absolute inset-0" {...box(p.w, p.h)}>
              <PanelBody i={i} x={0} y={0} />
            </svg>
            <div class="absolute inset-0 overflow-hidden">
              <svg class="absolute left-0" style={{ top: R, x: bandAt(i, t) }} {...box(BAND, p.h - 2 * R)}>
                <Band i={i} x={0} y={0} h={p.h - 2 * R} />
              </svg>
            </div>
          </div>
        );
      })}
      {FACES.map((f, i) => {
        const at = faceAt(i, t);
        return (
          <svg
            class="absolute"
            style={{ left: f.x - f.r, top: f.y - f.r, x: at.x - f.x, y: at.y - f.y, rotate: at.angle }}
            {...box(2 * f.r, 2 * f.r)}
          >
            <Face i={i} x={f.r} y={f.r} angle={0} />
          </svg>
        );
      })}
      <div class="absolute overflow-hidden" style={{ left: LOGO.x, top: LOGO.y, width: revealAt(t), height: LOGO.h }}>
        {/* Sized, or it shrinks to the clip's width. */}
        <svg class="absolute left-0 top-0" style={{ width: LOGO.w, height: LOGO.h }} {...box(LOGO.w, LOGO.h)}>
          <Logo />
        </svg>
      </div>
    </div>
  );
}
