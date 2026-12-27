import { describe, expect, it } from "vitest";
import { deriveSubagentElapsedMs, formatDuration } from "./orchestrationTiming.ts";

describe("deriveSubagentElapsedMs", () => {
  const startedAt = "2026-09-21T12:00:00.000Z";
  const completedAt = "2026-09-21T12:00:10.000Z";
  const now = Date.parse("2026-09-21T13:00:00.000Z");

  it.each(["idle", "completed", "failed"] as const)("does not count the age of %s work with unknown completion timing", (status) => {
    expect(deriveSubagentElapsedMs({ status, startedAt, completedAt: null }, now)).toBeNull();
    expect(deriveSubagentElapsedMs({ status, startedAt, completedAt }, now)).toBe(10_000);
  });

  it("counts a resumed activation despite a stale previous completion timestamp", () => {
    expect(deriveSubagentElapsedMs({ status: "running", startedAt, completedAt }, now)).toBe(3_600_000);
    expect(deriveSubagentElapsedMs({ status: "running", startedAt: null, completedAt: null }, now)).toBeNull();
  });

  it.each(["pending", "running", "waiting"] as const)("counts %s work up to now", (status) => {
    expect(deriveSubagentElapsedMs({ status, startedAt, completedAt: null }, now)).toBe(3_600_000);
  });

  it("clamps an end before the start to zero and refuses unreadable timestamps", () => {
    expect(deriveSubagentElapsedMs({ status: "running", startedAt, completedAt: null }, now - 7_200_000)).toBe(0);
    expect(deriveSubagentElapsedMs({ status: "completed", startedAt: completedAt, completedAt: startedAt }, now)).toBe(0);
    expect(deriveSubagentElapsedMs({ status: "running", startedAt: "not a date", completedAt: null }, now)).toBeNull();
    expect(deriveSubagentElapsedMs({ status: "completed", startedAt, completedAt: "not a date" }, now)).toBeNull();
    expect(deriveSubagentElapsedMs({ status: "running", startedAt, completedAt: null }, Number.NaN)).toBeNull();
  });
});

describe("formatDuration", () => {
  it.each([
    [59_000, "59s"],
    [59_500, "1m 0s"],
    [60_000, "1m 0s"],
    [720_000, "12m 0s"],
    [736_000, "12m 16s"],
    [3_600_000, "1h"],
    [3_660_000, "1h 1m 0s"],
  ])("formats %i milliseconds as %s", (durationMs, expected) => {
    expect(formatDuration(durationMs)).toBe(expected);
  });

  it.each([
    [Number.NaN, "0ms"],
    [Number.POSITIVE_INFINITY, "0ms"],
    [Number.NEGATIVE_INFINITY, "0ms"],
    [-1, "0ms"],
    [0, "1ms"],
    [0.4, "1ms"],
    [1.5, "2ms"],
    [999.4, "999ms"],
    [999.5, "1000ms"],
    [1_000, "1.0s"],
    [1_049, "1.0s"],
    [1_050, "1.1s"],
    [9_949, "9.9s"],
    [9_950, "10s"],
    [9_999, "10s"],
    [10_000, "10s"],
    [10_499, "10s"],
    [59_499, "59s"],
    [3_599_499, "59m 59s"],
    [3_599_500, "1h"],
    [3_601_000, "1h 1s"],
    [86_400_000, "24h"],
    [90_061_000, "25h 1m 1s"],
  ])("formats %d milliseconds as %s at the unit boundaries", (durationMs, expected) => {
    expect(formatDuration(durationMs)).toBe(expected);
  });
});
