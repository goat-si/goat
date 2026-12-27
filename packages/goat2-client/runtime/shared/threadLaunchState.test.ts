import { describe, expect, it } from "vitest";
import { ownLaunchLift } from "./threadLaunchState.ts";

describe("ownLaunchLift", () => {
  it("ranks approval over input over working over unseen", () => {
    const base = { hasPendingApprovals: false, hasPendingUserInput: false, runtimeStatus: "running", pendingBackgroundTaskCount: 0 };
    expect(ownLaunchLift({ ...base, hasPendingApprovals: true, hasPendingUserInput: true })).toBe("approval");
    expect(ownLaunchLift({ ...base, hasPendingUserInput: true }, "approval")).toBe("approval");
    expect(ownLaunchLift(base, "input")).toBe("input");
    expect(ownLaunchLift(base, undefined, true)).toBe("working");
    expect(ownLaunchLift({ ...base, runtimeStatus: "idle" }, undefined, true)).toBe("unseen");
    expect(ownLaunchLift({ ...base, runtimeStatus: "idle", pendingBackgroundTaskCount: 1 })).toBe("working");
    expect(ownLaunchLift({ ...base, runtimeStatus: null })).toBeNull();
  });
});
