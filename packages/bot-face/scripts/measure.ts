// Measures the engine's share of the budgets in section 4.5 of the design. Numbers to read, not a test: a busy machine
// changes them.
//   node --expose-gc --max-semi-space-size=128 packages/bot-face/scripts/measure.ts
import { Face } from "../src/engine/engine.ts";
import { item } from "../src/engine/math.ts";
import type { FaceRigId, FaceState } from "../src/engine/types.ts";

const FRAME = 1000 / 60;

function time(rig: FaceRigId): void {
  const face = new Face({ rig, seed: "measure", sizePx: 140, state: "idle" });
  const moves = ["spin", "flip", "headbutt", "inspect"] as const;
  const times: number[] = [];
  for (let i = 0; i < 20_000; i++) {
    // A new move every 1.5 s, so nearly every frame moves.
    if (i % 90 === 0) face.play(item(moves, (i / 90) % 4));
    const start = performance.now();
    face.advance(FRAME);
    face.frame();
    if (i >= 2000) times.push(performance.now() - start);
  }
  times.sort((a, b) => a - b);
  const at = (share: number) => item(times, Math.floor(times.length * share)).toFixed(4);
  console.log(rig + ": step and frame p50 " + at(0.5) + " ms, p95 " + at(0.95) + " ms, p99 " + at(0.99) + " ms");
}

/** Bytes allocated per frame over 10,000 frames, in windows too short for a collection to hide any. */
function allocated(rig: FaceRigId, state: FaceState, collect: () => void): void {
  const used = () => process.memoryUsage().heapUsed;
  const face = new Face({ rig, seed: "measure", sizePx: 140, state });
  const step = () => {
    face.advance(FRAME);
    face.frame();
  };
  for (let i = 0; i < 20_000; i++) step();
  const windows: number[] = [];
  collect();
  const before = used();
  for (let w = 0; w < 20; w++) {
    collect();
    const start = used();
    for (let i = 0; i < 500; i++) step();
    windows.push((used() - start) / 500);
  }
  collect();
  const kept = (used() - before) / 1024;
  windows.sort((a, b) => a - b);
  console.log(rig + " " + state + ": " + item(windows, 10).toFixed(0) + " bytes per frame (median), " + kept.toFixed(1) + " KB kept after 10,000 frames");
}

for (const rig of ["goat", "cat", "star"] as const) time(rig);
const { gc } = globalThis as { gc?: () => void };
if (gc === undefined) console.log("run with --expose-gc for the allocations");
else for (const rig of ["goat", "cat"] as const) for (const state of ["idle", "reading", "working", "sleeping"] as const) allocated(rig, state, gc);
