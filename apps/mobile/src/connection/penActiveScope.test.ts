import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import {
  claimPenActiveScope,
  currentPenActiveScope,
  resetPenActiveScopeForTests,
  subscribePenActiveScope,
} from "./penActiveScope";

describe("penActiveScope", () => {
  afterEach(() => {
    resetPenActiveScopeForTests();
  });

  it("publishes the newest live claim and hands the scope back when it is released", () => {
    const seen = vi.fn();
    subscribePenActiveScope(seen);
    const releaseA = claimPenActiveScope({ environmentId: "e1", threadId: "a" });
    const releaseB = claimPenActiveScope({ environmentId: "e2", threadId: "b" });
    expect(currentPenActiveScope()).toEqual({ environmentId: "e2", threadId: "b" });
    // Releasing a covered claim changes nothing on screen.
    releaseA();
    expect(currentPenActiveScope()).toEqual({ environmentId: "e2", threadId: "b" });
    releaseB();
    releaseB();
    expect(currentPenActiveScope()).toBeNull();
    expect(seen.mock.calls).toEqual([
      [{ environmentId: "e1", threadId: "a" }],
      [{ environmentId: "e2", threadId: "b" }],
      [null],
    ]);
  });

  it("returns to the claim below when the newest one is released", () => {
    const seen = vi.fn();
    const stop = subscribePenActiveScope(seen);
    const releaseA = claimPenActiveScope({ environmentId: "e1", threadId: "a" });
    const releaseB = claimPenActiveScope({ environmentId: "e1", threadId: "b" });
    releaseB();
    expect(currentPenActiveScope()).toEqual({ environmentId: "e1", threadId: "a" });
    stop();
    releaseA();
    expect(seen).toHaveBeenCalledTimes(3);
    expect(seen).toHaveBeenLastCalledWith({ environmentId: "e1", threadId: "a" });
  });
});
