/**
 * `gve/kit`: ready-made components built only from the `gve` library and supported Tailwind.
 * Each one reads time from its enclosing `<Sequence>`, has good-looking defaults, and takes
 * `class` to override them. All times are in seconds.
 *
 * @example
 * import { Sequence } from "gve"
 * import { Background, TitleCard, LowerThird } from "gve/kit"
 * export const meta = { width: 1920, height: 1080, fps: 30, duration: 6 }
 * export default function Video() {
 *   return (
 *     <div class="size-full">
 *       <Background preset="grid" />
 *       <Sequence duration={6}><TitleCard title="Hello" subtitle="From gve/kit" /></Sequence>
 *       <Sequence from={2} duration={3.5}><LowerThird name="Ada Lovelace" role="Engineer" /></Sequence>
 *     </div>
 *   )
 * }
 */

export { Callout, KineticText, LogoReveal, LowerThird, TitleCard } from "./titles.tsx";
export type { CalloutProps, KineticTextProps, LogoRevealProps, LowerThirdProps, TitleCardProps } from "./titles.tsx";
export { BarChart, Counter, LineChart, ProgressBar } from "./charts.tsx";
export type { BarChartProps, CounterProps, Datum, LineChartProps, ProgressBarProps } from "./charts.tsx";
export { CodeBlock } from "./code.tsx";
export type { CodeBlockProps } from "./code.tsx";
export { Background } from "./backgrounds.tsx";
export type { BackgroundProps } from "./backgrounds.tsx";
export { axisLabels, formatAs, formatNumber, scaleLinear, ticks } from "./numbers.ts";
export type { NumberFormat } from "./numbers.ts";
export { tokenize } from "./tokenize.ts";
export type { Lang, Token, TokenType } from "./tokenize.ts";
