import { describe, expect, it } from "vitest";
import { FAILED_START_SUMMARY, isFailedStartHold } from "./failedStart.ts";

const hold = {
  needsYou: { kind: "resend", summary: FAILED_START_SUMMARY },
  latestRunOutcome: "failed",
  activeRunId: null,
  openAsks: 0,
  openResends: 1,
};

describe("isFailedStartHold", () => {
  it("reads the engine start-failure resend hold as a failed run", () => {
    expect(isFailedStartHold(hold)).toBe(true);
    // Missing counters default to no asks and one resend.
    expect(isFailedStartHold({ needsYou: hold.needsYou, latestRunOutcome: "failed" })).toBe(true);
  });

  it("is false for no card and for every condition that does not hold", () => {
    expect(isFailedStartHold(null)).toBe(false);
    expect(isFailedStartHold(undefined)).toBe(false);
    expect(isFailedStartHold({ ...hold, needsYou: null })).toBe(false);
    expect(isFailedStartHold({ ...hold, needsYou: { kind: "question", summary: FAILED_START_SUMMARY } })).toBe(false);
    // An unconfirmed send's resend next to a failed run stays a needs-you item.
    expect(isFailedStartHold({ ...hold, needsYou: { kind: "resend", summary: "Your message may not have arrived." } })).toBe(false);
    expect(isFailedStartHold({ ...hold, needsYou: { kind: "resend" } })).toBe(false);
    expect(isFailedStartHold({ ...hold, latestRunOutcome: "completed" })).toBe(false);
    expect(isFailedStartHold({ ...hold, activeRunId: "run-2" })).toBe(false);
    expect(isFailedStartHold({ ...hold, openAsks: 1 })).toBe(false);
    expect(isFailedStartHold({ ...hold, openResends: 2 })).toBe(false);
  });
});
