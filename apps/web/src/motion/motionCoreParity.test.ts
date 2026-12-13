// @goat2/client/motion is mobile's motion entry until apps/mobile adopts @goat2/motion (the L1 client may not import the
// L2-leaf motion package, scripts/frontend-layers.json). This pins the subset mobile still reads to @goat2/motion.
import * as client from "@goat2/client/motion";
import * as motion from "@goat2/motion";
import { describe, expect, it } from "vitest";

function ownerSequence(create: typeof motion.createWorkShimmerArbiter): Array<number | null> {
  const arbiter = create();
  const owners: Array<number | null> = [];
  const steps: Array<() => void> = [
    () => arbiter.claim(1, 0),
    () => arbiter.claim(2, 2),
    () => arbiter.claim(3, 1),
    () => arbiter.claim(4, 2),
    () => arbiter.release(4),
    () => arbiter.release(2),
    () => arbiter.release(3),
    () => arbiter.release(1),
  ];
  for (const step of steps) {
    step();
    owners.push(arbiter.owner());
  }
  return owners;
}

describe("@goat2/client/motion stays pinned to @goat2/motion", () => {
  it("has the same tokens", () => {
    expect(client.MOTION_TOKENS).toEqual(motion.MOTION_TOKENS);
  });

  it("arbitrates shimmers the same way", () => {
    expect(ownerSequence(client.createWorkShimmerArbiter)).toEqual(ownerSequence(motion.createWorkShimmerArbiter));
  });
});
