// launchLift.ts: exact cases and an exhaustive parity sweep against GOAT 1's packages/shared/src/threadLaunchState.ts.
import { launchStateOfLift as v1LaunchStateOfLift, ownLaunchLift as v1OwnLaunchLift } from "@goat2/client/runtime/shared/threadLaunchState";
import { describe, expect, it } from "vitest";
import { launchStateOfLift, ownLaunchLift, type LaunchAttention, type LaunchLift } from "./launchLift";

const STATUSES = [null, undefined, "", "preparing", "starting", "running", "waiting", "queued", "idle", "failed", "completed", "interrupted", "Running"];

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

  it("matches GOAT 1 over every flag, status, delegated request and unseen mark", () => {
    let compared = 0;
    for (const hasPendingApprovals of [false, true]) for (const hasPendingUserInput of [false, true])
      for (const runtimeStatus of STATUSES) for (const pendingBackgroundTaskCount of [0, 1, 3])
        for (const delegated of [undefined, "approval", "input"] as const) for (const unseen of [undefined, false, true]) {
          const input = { hasPendingApprovals, hasPendingUserInput, runtimeStatus, pendingBackgroundTaskCount };
          expect(ownLaunchLift(input, delegated as LaunchAttention | undefined, unseen), JSON.stringify({ input, delegated, unseen }))
            .toBe(v1OwnLaunchLift(input, delegated, unseen));
          compared++;
        }
    expect(compared).toBe(2 * 2 * STATUSES.length * 3 * 3 * 3);
  });
});

describe("launchStateOfLift", () => {
  it("matches GOAT 1 for every lift", () => {
    const lifts: Array<LaunchLift | null> = [null, "approval", "input", "working", "unseen"];
    expect(lifts.map(launchStateOfLift)).toEqual(["finished", "attention", "attention", "working", "finished"]);
    for (const lift of lifts) expect(launchStateOfLift(lift)).toBe(v1LaunchStateOfLift(lift));
  });
});
