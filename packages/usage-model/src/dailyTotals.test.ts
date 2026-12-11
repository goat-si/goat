import type { DailyTotals as V1DailyTotals } from "@goat2/shared/usageMerge";
import { formatDayShort as v1FormatDayShort } from "@goat2/shared/usageFormat";
import { describe, expect, it } from "vitest";
import { formatDayShort, type DailyTotals } from "./index.ts";

describe("daily chart helpers", () => {
  it("labels days exactly like the GOAT 1 helper", () => {
    for (const day of [
      "2026-01-01",
      "2026-12-31",
      "2026-02-09",
      "2026-13-01",
      "2026-12",
      "2026",
      "",
      "not-a-day",
    ]) {
      expect(formatDayShort(day), day).toBe(v1FormatDayShort(day));
    }
    expect(formatDayShort("2026-12-11")).toBe("Dec 11");
  });

  it("keeps DailyTotals interchangeable with the GOAT 1 type", () => {
    const day: DailyTotals = {
      day: "2026-12-11",
      costUsd: 1.5,
      totalTokens: 1200,
      byProvider: new Map([["codex", { costUsd: 1.5, totalTokens: 1200 }]]),
    };
    const v1: V1DailyTotals = day;
    const back: DailyTotals = v1;
    expect(back).toBe(day);
  });
});
