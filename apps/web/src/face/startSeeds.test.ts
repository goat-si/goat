// @vitest-environment node
import { createFaceEngine, type FaceRigId } from "@goat2/bot-face/engine";
import { expect, it } from "vitest";
import { START_SEEDS } from "./startSeeds.ts";

const CALM_START_MS = 8000;

/** Whether the face turns all the way before the time is over. In a spin and in a flip the eyes go behind the head. */
function turns(seed: string, rig: FaceRigId, sizePx: number): boolean {
  const engine = createFaceEngine({ rig, seed, sizePx, state: "working" });
  for (let t = 0; t < CALM_START_MS; ) {
    const step = Math.max(16, Math.min(engine.nextWakeMs(), CALM_START_MS - t));
    engine.advance(step);
    t += step;
    if (engine.frame().layers.some(({ role, points }) => role === "eyes" && points.length === 0)) return true;
  }
  return false;
}

it("starts a working face with seeds that bring no full turn at first", () => {
  const found: string[] = [];
  for (let i = 0; found.length < START_SEEDS.length && i < 5000; i++) {
    const seed = String(i);
    const early = (["goat", "cat"] as const).some((rig) => [40, 140].some((size) => turns(seed, rig, size)));
    if (!early) found.push(seed);
  }
  expect(START_SEEDS).toHaveLength(17);
  expect(START_SEEDS, "the seeds the engine asks for now: " + found.join(" ")).toEqual(found);
  // It plays 8 s of motion for every seed it tries, 1 to 2 s of work that a busy machine stretches.
}, 20_000);
