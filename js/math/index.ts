/**
 * `gve/math`: LaTeX as shapes that write themselves and turn into one another.
 *
 * @example
 * import { Morph, tex, Write } from "gve/math"
 * export const meta = { width: 1920, height: 1080, fps: 30, duration: 6 }
 * const at = { x: 960, y: 560, size: 120 }
 * const square = tex("(a+b)^2", at)
 * const colors = { a: "#58c4dd", b: "#83c167" }
 * // Written until 2 s, then it turns into the next step.
 * export default ({ t }: { t: number }) => (
 *   <svg viewBox="0 0 1920 1080" class="size-full bg-black">
 *     {t < 2
 *       ? <Write glyphs={square} colors={colors} />
 *       : <Morph from={square} to={tex("a^2 + 2ab + b^2", at)} delay={2} colors={colors} />}
 *   </svg>
 * )
 */

export { glyphPath, tex } from "./tex.ts";
export type { Glyph, Quad, TexOptions } from "./tex.ts";
export { Morph, Write } from "./draw.tsx";
export type { MorphProps, WriteProps } from "./draw.tsx";
