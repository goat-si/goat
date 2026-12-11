import { describe, expect, it } from "vite-plus/test";
import { buildUsageSummaryFromLedgerSnapshot } from "./usageMethods.ts";

const aggregate = (totalTokens: number) => ({
  eventCount: 1, inputTokens: totalTokens, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 0, reasoningTokens: 0,
  totalTokens, cacheHitRate: 0, estimatedCostUsd: 0, effectiveCostUsd: 0, pricedEventCount: 1, unpricedEventCount: 0,
});
const bucket = (window: string, dayTokens: number, providerTokens: number) => ({
  window,
  totals: aggregate(providerTokens),
  byProvider: [{ provider: "codex", aggregate: aggregate(providerTokens) }],
  byModel: [{ provider: "codex", model: "gpt-5.5", aggregate: aggregate(providerTokens) }],
  byDay: [{ day: "2026-12-11", provider: "codex", aggregate: aggregate(dayTokens) }],
  bySession: [],
});
const snapshot = (allProviderTokens: number) =>
  ({
    generatedAt: "2026-12-11T09:00:00Z",
    today: bucket("today", 1, 1),
    week7d: bucket("week7d", 1, 1),
    month30d: bucket("month30d", 1, 1),
    all: bucket("all", 1, allProviderTokens),
  }) as never;
const messages = (summary: ReturnType<typeof buildUsageSummaryFromLedgerSnapshot>) =>
  summary.sources.map((source) => source.message).filter((message) => message !== null);

describe("ledger projection for an all-time window", () => {
  const input = { hostId: "host", now: Date.parse("2026-12-11T12:00:00Z"), timeZone: "UTC", sinceDay: "2000-01-01", untilDay: "2026-12-11" };

  it("says when the host's kept day rows leave older usage out of the totals", () => {
    const summary = buildUsageSummaryFromLedgerSnapshot({ ...input, snapshot: snapshot(101) });
    expect(messages(summary).join(" ")).toContain("older usage is not in these totals");
  });

  it("says nothing when the day rows cover the totals", () => {
    expect(messages(buildUsageSummaryFromLedgerSnapshot({ ...input, snapshot: snapshot(1) }))).toEqual([]);
  });
});
