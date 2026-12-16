// Long benchmark: the three 16:9 templates back to back, twice (102 s, 3060 frames).
// Run via bench/long.sh, which puts the templates next to this file.
import { Sequence } from "gve"
import Explainer from "./explainer/scene.tsx"
import Launch from "./product-launch/scene.tsx"
import Story from "./data-story/scene.tsx"

export const meta = { width: 1920, height: 1080, fps: 30, duration: 102 }

const parts = [
  { name: "explainer", Scene: Explainer, duration: 19 },
  { name: "product-launch", Scene: Launch, duration: 16 },
  { name: "data-story", Scene: Story, duration: 16 },
]
const timeline = [...parts, ...parts].map((part, i, all) => ({
  ...part,
  from: all.slice(0, i).reduce((sum, p) => sum + p.duration, 0),
}))

export default function Long() {
  return (
    <div class="size-full bg-black">
      {timeline.map(({ name, Scene, from, duration }) => (
        <Sequence name={name} from={from} duration={duration}>
          <Scene />
        </Sequence>
      ))}
    </div>
  )
}
