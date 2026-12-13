import { describe, expect, it } from "vitest";
import { buildGoalControlCommand, canPauseGoal, canResumeGoal } from "./goalControl.ts";

describe("goalControl", () => {
  it("computes pause/resume eligibility from goal status and working state", () => {
    expect(canPauseGoal({ status: "active" })).toBe(true);
    expect(canPauseGoal({ status: "paused" })).toBe(false);
    expect(canPauseGoal(null)).toBe(false);

    expect(canResumeGoal({ status: "paused" }, false)).toBe(true);
    expect(canResumeGoal({ status: "blocked" }, false)).toBe(true);
    expect(canResumeGoal({ status: "usage_limited" }, false)).toBe(true);
    expect(canResumeGoal({ status: "budget_limited" }, false)).toBe(true);
    expect(canResumeGoal({ status: "complete" }, false)).toBe(false);
    expect(canResumeGoal({ status: "paused" }, true)).toBe(false);
    expect(canResumeGoal({ status: "active" }, false)).toBe(false);
  });

  it("builds goal_control client frames", () => {
    expect(buildGoalControlCommand({ threadId: "t1", action: "pause" })).toEqual({
      type: "goal_control",
      threadId: "t1",
      action: "pause",
    });
  });
});
