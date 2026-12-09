// agentDuration.ts: GOAT 1's cases (packages/v1/shared/src/orchestrationTiming.test.ts), unit boundary cases, and a
// parity sweep comparing the local formatDuration with the GOAT 1 module.
import * as v1 from "@goat/shared/orchestrationTiming";
import { describe, expect, it } from "vitest";
import { formatDuration } from "./agentDuration";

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
