import { describe, expect, it } from "vitest";
import { MOTION_TOKENS, createWorkShimmerArbiter } from "./index.ts";

describe("@goat2/client/motion (mobile subset)", () => {
  it("keeps the shared duration and governance tokens", () => {
    expect(MOTION_TOKENS.durations.disclosureMs).toBe(180);
    expect(MOTION_TOKENS.governance.idleFreezeMs).toBe(20_000);
    expect(MOTION_TOKENS.governance.mobileShimmerSweepMs).toBe(1_350);
    expect(MOTION_TOKENS.governance.mobileShimmerPauseMs).toBe(1_450);
    expect(MOTION_TOKENS.governance.mobileShimmerSteps).toBe(12);
  });

  it("grants at most one shimmer by rank, newest claim first on a tie", () => {
    const arbiter = createWorkShimmerArbiter();
    arbiter.claim(1, 0);
    arbiter.claim(2, 2);
    arbiter.claim(3, 1);
    expect(arbiter.owner()).toBe(2);
    arbiter.claim(4, 2);
    expect(arbiter.owner()).toBe(4);
    arbiter.release(4);
    arbiter.release(2);
    expect(arbiter.owner()).toBe(3);
  });
});
