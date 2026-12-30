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

describe("@goat2/motion", () => {
  it("keeps the mobile shimmer cadence", () => {
    expect(motion.MOTION_TOKENS.governance).toMatchObject({
      mobileShimmerSweepMs: 1_350,
      mobileShimmerPauseMs: 1_450,
      mobileShimmerSteps: 12,
    });
  });

  it("restores the next shimmer owner after each release", () => {
    expect(ownerSequence(motion.createWorkShimmerArbiter)).toEqual([1, 2, 2, 4, 2, 3, 1, null]);
  });
});
