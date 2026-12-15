// Bundled families, weights (300 to 700), italics, and text-transform.
export const meta = { width: 320, height: 180, fps: 30, duration: 1 };

export default function Fonts() {
  return (
    <div class="size-full bg-white px-3 py-2 text-[14px] leading-normal text-black">
      <p class="font-sans">Sans regular <span class="font-semibold">semibold</span> <b>bold</b> <i>italic</i></p>
      <p class="font-light">Sans light 300 <span class="font-medium">medium 500</span> <span class="font-normal">normal</span></p>
      <p class="font-serif">Serif regular <b>bold</b> <i>italic</i> <b><i>both</i></b></p>
      <p class="font-mono">Mono 0123 <b>bold</b> <i>italic</i></p>
      <p class="uppercase">uppercase <span class="normal-case">but not this</span></p>
      <p class="lowercase">LOWERCASE Words</p>
      <p class="capitalize">capitalize each word, don't (punctuation)</p>
    </div>
  );
}
