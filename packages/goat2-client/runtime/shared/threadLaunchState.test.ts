import { describe, expect, it } from "vitest";
import { launchStateOfLift, ownLaunchLift } from "./threadLaunchState.ts";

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

  it.each(["preparing", "starting", "running", "waiting", "queued"])("reads a %s runtime as working", (runtimeStatus) => {
    expect(ownLaunchLift({ hasPendingApprovals: false, hasPendingUserInput: false, runtimeStatus, pendingBackgroundTaskCount: 0 })).toBe("working");
  });

  it.each(["idle", "completed", "failed", "stopped", undefined])("reads a %s runtime as finished", (runtimeStatus) => {
    const thread = { hasPendingApprovals: false, hasPendingUserInput: false, runtimeStatus, pendingBackgroundTaskCount: 0 };
    expect(ownLaunchLift(thread)).toBeNull();
    expect(ownLaunchLift(thread, "approval")).toBe("approval");
  });
});

describe("launchStateOfLift", () => {
  it.each([
    ["approval", "attention"],
    ["input", "attention"],
    ["working", "working"],
    ["unseen", "finished"],
    [null, "finished"],
  ] as const)("shows %s as %s", (lift, state) => {
    expect(launchStateOfLift(lift)).toBe(state);
  });
});
