// Measures one step plus one frame, the budget in section 4.5 of the design. A number to read, not a test: a busy
// machine changes it.
//   node packages/bot-face/scripts/measure.ts
import { Face } from "../src/engine/engine.ts";
import type { FaceRigId } from "../src/engine/types.ts";
import { item } from "../src/engine/math.ts";

const FRAMES = 20_000;

for (const rig of ["goat", "cat", "star"] as FaceRigId[]) {
  const face = new Face({ rig, seed: "measure", sizePx: 140, state: "idle" });
  const times: number[] = [];
  for (let i = 0; i < FRAMES; i++) {
    // A new move every 1.5 s, so nearly every frame moves.
    if (i % 90 === 0) face.play(item((["spin", "flip", "headbutt", "inspect"] as const), (i / 90) % 4));
    const start = performance.now();
    face.advance(1000 / 60);
    face.frame();
    if (i >= 2000) times.push(performance.now() - start);
  }
  times.sort((a, b) => a - b);
  const at = (share: number) => item(times, Math.floor(times.length * share)).toFixed(4);
  console.log(rig + ": p50 " + at(0.5) + " ms, p95 " + at(0.95) + " ms, p99 " + at(0.99) + " ms over " + times.length + " frames");
}
