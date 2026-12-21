// SVG bench (#81), variant (b): the picture of transformed.tsx as one full-frame SVG whose paths,
// clips and gradients are written at their positions every frame, so every frame parses and
// rasterizes 1280×720 of SVG.

import { useTime } from "gve";
import { Background, Band, FACES, Face, LOGO, Logo, PANELS, PanelBody, R, bandAt, faceAt, meta, panelAt, revealAt } from "./glass";

export { meta };

export default function Rewritten() {
  const t = useTime();
  return (
    <div class="relative size-full">
      <svg class="absolute inset-0" width={meta.width} height={meta.height} viewBox={`0 0 ${meta.width} ${meta.height}`}>
        <Background />
        {PANELS.map((p, i) => {
          const at = panelAt(i, t);
          return (
            <g>
              <PanelBody i={i} x={at.x} y={at.y} />
              <g clipPath={`url(#body${i})`}>
                <Band i={i} x={at.x + bandAt(i, t)} y={at.y + R} h={p.h - 2 * R} />
              </g>
            </g>
          );
        })}
        {FACES.map((_, i) => {
          const at = faceAt(i, t);
          return <Face i={i} x={at.x} y={at.y} angle={at.angle} />;
        })}
        <defs>
          <clipPath id="reveal">
            <rect width={revealAt(t).toFixed(2)} height={LOGO.h} />
          </clipPath>
        </defs>
        <g transform={`translate(${LOGO.x} ${LOGO.y})`}>
          <g clipPath="url(#reveal)">
            <Logo />
          </g>
        </g>
      </svg>
    </div>
  );
}
