// agentDuration.ts: GOAT 1's cases (packages/v1/shared/src/orchestrationTiming.test.ts), unit boundary cases, and
// parity sweeps comparing the local formatDuration and deriveSubagentElapsedMs with the GOAT 1 module.
import * as v1 from "@goat/shared/orchestrationTiming";
import { describe, expect, it } from "vitest";
import { deriveSubagentElapsedMs, formatDuration } from "./agentDuration";

describe("deriveSubagentElapsedMs", () => {
  const startedAt = "2026-09-21T12:00:00.000Z";
  const completedAt = "2026-09-21T12:00:10.000Z";
  const now = Date.parse("2026-09-21T13:00:00.000Z");

  it.each(["idle", "completed", "failed"] as const)("does not count the age of %s work with unknown completion timing (GOAT 1 case)", (status) => {
    expect(deriveSubagentElapsedMs({ status, startedAt, completedAt: null }, now)).toBeNull();
    expect(deriveSubagentElapsedMs({ status, startedAt, completedAt }, now)).toBe(10_000);
  });

  it("counts a resumed activation despite a stale previous completion timestamp (GOAT 1 case)", () => {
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

  it("matches GOAT 1 over statuses, timestamps and clocks", () => {
    const statuses = ["pending", "running", "waiting", "idle", "completed", "failed"] as const;
    const stamps = [null, startedAt, completedAt, "2026-09-21T11:59:59.999Z", "", "not a date", "2026-09-21"];
    const clocks = [now, 0, -1, Number.NaN, Number.POSITIVE_INFINITY, Date.parse(startedAt), Date.parse(startedAt) - 1];
    for (const status of statuses) {
      for (const start of stamps) {
        for (const end of stamps) {
          for (const clock of clocks) {
            const agent = { status, startedAt: start, completedAt: end };
            expect(deriveSubagentElapsedMs(agent, clock), JSON.stringify([agent, clock])).toBe(v1.deriveSubagentElapsedMs(agent, clock));
          }
        }
      }
    }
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
  ])("formats %i milliseconds as %s (GOAT 1 cases)", (durationMs, expected) => {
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

  it("matches GOAT 1 over a sweep of durations", () => {
    const samples: number[] = [Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY, -0, -0.5, Number.MAX_VALUE];
    for (let ms = 0; ms <= 4_000_000; ms += 997) samples.push(ms, ms + 0.5, ms - 0.5);
    for (const edge of [1_000, 10_000, 59_500, 60_000, 3_600_000]) {
      for (let delta = -600; delta <= 600; delta += 0.25) samples.push(edge + delta);
    }
    for (const durationMs of samples) {
      expect(formatDuration(durationMs), String(durationMs)).toBe(v1.formatDuration(durationMs));
    }
  });
});
