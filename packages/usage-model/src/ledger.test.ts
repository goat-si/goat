import { describe, expect, it } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import type { UsageProviderKind } from "@goat/contracts";
import {
  aggregateLedgerBucket,
  availableUsageProvidersWithLedger,
  buildLedgerDailyChartSeries,
  ledgerProviderToDriver,
  ledgerProviderToUsageProviderKind,
  selectLedgerBucket,
  type UsageLedgerAggregate,
  type UsageLedgerBucket,
  type UsageLedgerSnapshot,
  type UsageLedgerWindow,
} from "./ledger.ts";

function makeAgg(partial: Partial<UsageLedgerAggregate> = {}): UsageLedgerAggregate {
  const inputTokens = partial.inputTokens ?? 0;
  const cacheReadTokens = partial.cacheReadTokens ?? 0;
  const cacheWriteTokens = partial.cacheWriteTokens ?? 0;
  const outputTokens = partial.outputTokens ?? 0;
  const reasoningTokens = partial.reasoningTokens ?? 0;
  const totalTokens =
    partial.totalTokens ??
    inputTokens + cacheReadTokens + cacheWriteTokens + outputTokens + reasoningTokens;
  const totalInput = inputTokens + cacheReadTokens + cacheWriteTokens;
  const cacheHitRate =
    partial.cacheHitRate ?? (totalInput > 0 ? cacheReadTokens / totalInput : 0);
  const estimatedCostUsd = partial.estimatedCostUsd ?? 0;
  const reportedCostUsd = partial.reportedCostUsd;
  const effectiveCostUsd = partial.effectiveCostUsd ?? reportedCostUsd ?? estimatedCostUsd;
  return {
    eventCount: partial.eventCount ?? (totalTokens > 0 ? 1 : 0),
    inputTokens,
    cacheReadTokens,
    cacheWriteTokens,
    outputTokens,
    reasoningTokens,
    totalTokens,
    cacheHitRate,
    estimatedCostUsd,
    ...(reportedCostUsd !== undefined ? { reportedCostUsd } : {}),
    effectiveCostUsd,
    pricedEventCount: partial.pricedEventCount ?? (effectiveCostUsd > 0 ? 1 : 0),
    unpricedEventCount: partial.unpricedEventCount ?? 0,
  };
}

function emptyBucket(window: UsageLedgerWindow): UsageLedgerBucket {
  return {
    window,
    totals: makeAgg(),
    byProvider: [],
    byModel: [],
    byDay: [],
    bySession: [],
  };
}

function makeCard(id: string, title: string): ThreadCard {
  return {
    id,
    kind: "thread",
    title,
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd: "/tmp/repo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    followUpMode: "queue",
    archivedAt: null,
    updatedAt: "2026-12-01T10:00:00.000Z",
    epoch: "epoch-1",
    appliedSeq: 1,
    cardSeq: 1,
    contextUsage: {
      usedTokens: 50_000,
      maxTokens: 200_000,
    },
  };
}

function sampleSnapshot(): UsageLedgerSnapshot {
  const codexAgg = makeAgg({
    eventCount: 12,
    inputTokens: 200_000,
    cacheReadTokens: 600_000,
    cacheWriteTokens: 0,
    outputTokens: 150_000,
    reasoningTokens: 50_000,
    totalTokens: 1_000_000,
    estimatedCostUsd: 3.2,
    effectiveCostUsd: 3.2,
    pricedEventCount: 12,
  });
  const claudeAgg = makeAgg({
    eventCount: 8,
    inputTokens: 100_000,
    cacheReadTokens: 300_000,
    cacheWriteTokens: 100_000,
    outputTokens: 100_000,
    reasoningTokens: 0,
    totalTokens: 600_000,
    reportedCostUsd: 4.5,
    estimatedCostUsd: 0,
    effectiveCostUsd: 4.5,
    pricedEventCount: 8,
  });

  const week7d: UsageLedgerBucket = {
    window: "week7d",
    totals: makeAgg({
      eventCount: 20,
      inputTokens: 300_000,
      cacheReadTokens: 900_000,
      cacheWriteTokens: 100_000,
      outputTokens: 250_000,
      reasoningTokens: 50_000,
      totalTokens: 1_600_000,
      estimatedCostUsd: 3.2,
      reportedCostUsd: 4.5,
      effectiveCostUsd: 7.7,
      pricedEventCount: 20,
    }),
    byProvider: [
      { provider: "codex", aggregate: codexAgg },
      { provider: "claude", aggregate: claudeAgg },
    ],
    byModel: [
      { provider: "codex", model: "gpt-6.1-sol", aggregate: codexAgg },
      { provider: "claude", model: "claude-opus-4-6", aggregate: claudeAgg },
    ],
    byDay: [
      {
        day: "2026-11-27",
        provider: "codex",
        aggregate: makeAgg({ totalTokens: 400_000, effectiveCostUsd: 1.2, estimatedCostUsd: 1.2 }),
      },
      {
        day: "2026-11-29",
        provider: "claude",
        aggregate: makeAgg({ totalTokens: 600_000, effectiveCostUsd: 4.5, reportedCostUsd: 4.5 }),
      },
      {
        day: "2026-12-01",
        provider: "codex",
        aggregate: makeAgg({ totalTokens: 600_000, effectiveCostUsd: 2.0, estimatedCostUsd: 2.0 }),
      },
    ],
    bySession: [
      {
        provider: "codex",
        sessionId: "t-live",
        models: ["gpt-6.1-sol"],
        firstSeen: "2026-12-01T08:00:00.000Z",
        lastSeen: "2026-12-01T11:00:00.000Z",
        aggregate: codexAgg,
      },
      {
        provider: "claude",
        sessionId: "cli-session-abc",
        models: ["claude-opus-4-6"],
        firstSeen: "2026-11-29T09:00:00.000Z",
        lastSeen: "2026-11-29T10:30:00.000Z",
        aggregate: claudeAgg,
      },
    ],
  };

  const today: UsageLedgerBucket = {
    window: "today",
    totals: makeAgg({ totalTokens: 600_000, effectiveCostUsd: 2.0, estimatedCostUsd: 2.0 }),
    byProvider: [{ provider: "codex", aggregate: makeAgg({ totalTokens: 600_000, effectiveCostUsd: 2.0, estimatedCostUsd: 2.0 }) }],
    byModel: [{ provider: "codex", model: "gpt-6.1-sol", aggregate: makeAgg({ totalTokens: 600_000, effectiveCostUsd: 2.0, estimatedCostUsd: 2.0 }) }],
    byDay: [{ day: "2026-12-01", provider: "codex", aggregate: makeAgg({ totalTokens: 600_000, effectiveCostUsd: 2.0, estimatedCostUsd: 2.0 }) }],
    bySession: [],
  };

  return {
    generatedAt: "2026-12-01T12:00:00.000Z",
    today,
    week7d,
    month30d: { ...week7d, window: "month30d" },
    quarter90d: { ...week7d, window: "quarter90d" },
    all: { ...week7d, window: "all" },
  };
}

describe("@goat2/usage-model ledger helpers", () => {
  it("selects the matching bucket for each UsageLedgerRange", () => {
    const snap = sampleSnapshot();
    expect(selectLedgerBucket(snap, "today").window).toBe("today");
    expect(selectLedgerBucket(snap, "7d").window).toBe("week7d");
    expect(selectLedgerBucket(snap, "30d").window).toBe("month30d");
    expect(selectLedgerBucket(snap, "90d").window).toBe("quarter90d");
    expect(selectLedgerBucket(snap, "all").window).toBe("all");
  });

  it("maps ledger providers to UsageProviderKind and driver safely", () => {
    expect(ledgerProviderToUsageProviderKind("codex")).toBe("codex");
    expect(ledgerProviderToUsageProviderKind("claude")).toBe("claude");
    expect(ledgerProviderToUsageProviderKind("antigravity")).toBe("antigravity");
    expect(ledgerProviderToUsageProviderKind("cursor")).toBe("cursor");
    expect(ledgerProviderToUsageProviderKind("opencode")).toBe("opencode");
    expect(ledgerProviderToUsageProviderKind("grok")).toBe("grok");
    expect(ledgerProviderToUsageProviderKind("gemini")).toBeNull();
    expect(ledgerProviderToUsageProviderKind("other")).toBeNull();
    expect(ledgerProviderToUsageProviderKind("toString")).toBeNull();
    expect(ledgerProviderToUsageProviderKind("__proto__")).toBeNull();

    expect(ledgerProviderToDriver("codex")).toBe("codex");
    expect(ledgerProviderToDriver("claude")).toBe("claudeAgent");
    expect(ledgerProviderToDriver("antigravity")).toBe("antigravity");
    expect(ledgerProviderToDriver("cursor")).toBe("cursor");
    expect(ledgerProviderToDriver("opencode")).toBe("opencode");
    expect(ledgerProviderToDriver("gemini")).toBe("gemini");
    expect(ledgerProviderToDriver("grok")).toBe("grok");
  });

  it("aggregates a ledger bucket, matches live cards, and filters hidden providers consistently", () => {
    const snap = sampleSnapshot();
    const cards = { "t-live": makeCard("t-live", "Active Codex thread") };

    const full = aggregateLedgerBucket({ bucket: snap.week7d, cards });
    expect(full.source).toBe("ledger");
    expect(full.totalTokens).toBe(1_600_000);
    expect(full.totalUncachedInputTokens).toBe(300_000);
    expect(full.totalCachedInputTokens).toBe(900_000);
    expect(full.totalCacheWriteTokens).toBe(100_000);
    expect(full.totalOutputTokens).toBe(250_000);
    expect(full.totalReasoningTokens).toBe(50_000);
    expect(full.totalCostUsd).toBeCloseTo(7.7, 6);
    expect(full.eventCount).toBe(20);
    expect(full.sessionCount).toBe(2);
    expect(full.providers.map((p) => p.driver)).toEqual(["codex", "claudeAgent"]);
    expect(full.models.map((m) => m.model)).toEqual(["gpt-6.1-sol", "claude-opus-4-6"]);
    expect(full.topThreads).toHaveLength(2);
    expect(full.topThreads[0]).toMatchObject({
      threadId: "t-live",
      title: "Active Codex thread",
      isCliSession: false,
      contextPercent: 25,
    });
    expect(full.topThreads[1]).toMatchObject({
      threadId: "cli-session-abc",
      title: "cli-session-abc",
      isCliSession: true,
      contextPercent: null,
    });

    // Hiding Claude removes Claude from totals, providers, models, and sessions completely.
    const hidden = new Set<UsageProviderKind>(["claude"]);
    const filtered = aggregateLedgerBucket({
      bucket: snap.week7d,
      cards,
      hiddenProviders: hidden,
    });
    expect(filtered.totalTokens).toBe(1_000_000);
    expect(filtered.totalCacheWriteTokens).toBe(0);
    expect(filtered.totalCostUsd).toBeCloseTo(3.2, 6);
    expect(filtered.eventCount).toBe(12);
    expect(filtered.sessionCount).toBe(1);
    expect(filtered.providers.map((p) => p.driver)).toEqual(["codex"]);
    expect(filtered.models.map((m) => m.model)).toEqual(["gpt-6.1-sol"]);
    expect(filtered.topThreads.map((t) => t.threadId)).toEqual(["t-live"]);
  });

  it("applies custom priceOverrides per model and propagates updated cost to provider shares and totals", () => {
    const snap = sampleSnapshot();
    const breakdown = aggregateLedgerBucket({
      bucket: snap.week7d,
      priceOverrides: {
        "claude-opus-4-6": {
          inputCostPerMillionTokens: 10,
          outputCostPerMillionTokens: 50,
          cacheReadCostPerMillionTokens: 1,
          cacheWriteCostPerMillionTokens: 12.5,
        },
      },
    });

    // Claude override math:
    // input: 100k * $10/M = $1.00
    // cacheRead: 300k * $1/M = $0.30
    // cacheWrite: 100k * $12.5/M = $1.25
    // output+reasoning: 100k * $50/M = $5.00
    // total Claude override = $7.55 (was $4.50)
    // cache savings: 300k * ($10 - $1)/M = $2.70
    const claudeModel = breakdown.models.find((m) => m.model === "claude-opus-4-6");
    expect(claudeModel?.costUsd).toBeCloseTo(7.55, 6);
    expect(claudeModel?.costEstimated).toBe(true);
    expect(claudeModel?.cacheSavingsUsd).toBeCloseTo(2.7, 6);

    const claudeProvider = breakdown.providers.find((p) => p.providerKind === "claude");
    expect(claudeProvider?.costUsd).toBeCloseTo(7.55, 6);

    // Overall total: Codex $3.20 + Claude override $7.55 = $10.75
    expect(breakdown.totalCostUsd).toBeCloseTo(10.75, 6);
    expect(breakdown.totalCacheSavingsUsd).toBeCloseTo(2.7, 6);
    expect(breakdown.categoryCostUsd.input).toBeCloseTo(1.0, 6);
    expect(breakdown.categoryCostUsd.cacheRead).toBeCloseTo(0.3, 6);
    expect(breakdown.categoryCostUsd.cacheWrite).toBeCloseTo(1.25, 6);
    expect(breakdown.categoryCostUsd.output).toBeCloseTo(5.0, 6);
    expect(breakdown.categoryCostUsd.unsplit).toBeCloseTo(3.2, 6);

    // Single-model session also reflects the override.
    const claudeSession = breakdown.topThreads.find((t) => t.threadId === "cli-session-abc");
    expect(claudeSession?.costUsd).toBeCloseTo(7.55, 6);
  });

  it("builds UsageProviderChart-compatible DailyTotals across 7d, 30d, today, and all ranges with hidden provider filtering", () => {
    const snap = sampleSnapshot();
    const nowMs = Date.parse("2026-12-01T15:00:00.000Z");

    const series7d = buildLedgerDailyChartSeries(snap.week7d, new Set(), "7d", nowMs, "UTC");
    expect(series7d.days).toEqual([
      "2026-11-25",
      "2026-11-26",
      "2026-11-27",
      "2026-11-28",
      "2026-11-29",
      "2026-11-30",
      "2026-12-01",
    ]);
    expect(series7d.providers).toEqual(["codex", "claude"]);
    expect(series7d.daily).toHaveLength(7);
    expect(series7d.daily[0]?.totalTokens).toBe(0); // contiguous zero-filled idle day
    expect(series7d.daily[2]?.totalTokens).toBe(400_000);
    expect(series7d.daily[2]?.byProvider.get("codex")).toEqual({
      totalTokens: 400_000,
      costUsd: 1.2,
    });
    expect(series7d.daily[4]?.byProvider.get("claude")).toEqual({
      totalTokens: 600_000,
      costUsd: 4.5,
    });

    // Filtering out Claude removes it from chart providers and daily values.
    const filtered7d = buildLedgerDailyChartSeries(
      snap.week7d,
      new Set<UsageProviderKind>(["claude"]),
      "7d",
      nowMs,
      "UTC",
    );
    expect(filtered7d.providers).toEqual(["codex"]);
    expect(filtered7d.daily[4]?.totalTokens).toBe(0);

    // 30d fills 30 contiguous calendar days ending at today.
    const series30d = buildLedgerDailyChartSeries(snap.month30d, new Set(), "30d", nowMs, "UTC");
    expect(series30d.days).toHaveLength(30);
    expect(series30d.days[0]).toBe("2026-11-02");
    expect(series30d.days[29]).toBe("2026-12-01");

    // today produces a single day.
    const seriesToday = buildLedgerDailyChartSeries(snap.today, new Set(), "today", nowMs, "UTC");
    expect(seriesToday.days).toEqual(["2026-12-01"]);
    expect(seriesToday.daily[0]?.totalTokens).toBe(600_000);

    // all spans observed min..max days contiguously.
    const seriesAll = buildLedgerDailyChartSeries(snap.all, new Set(), "all", nowMs, "UTC");
    expect(seriesAll.days).toEqual([
      "2026-11-27",
      "2026-11-28",
      "2026-11-29",
      "2026-11-30",
      "2026-12-01",
    ]);
  });

  it("includes ledger-only providers in availableUsageProvidersWithLedger and handles empty buckets cleanly", () => {
    const snap = sampleSnapshot();
    const providers = availableUsageProvidersWithLedger([], {}, snap);
    expect(providers).toEqual(["codex", "claude"]);

    const empty = emptyBucket("week7d");
    const emptyBreakdown = aggregateLedgerBucket({ bucket: empty });
    expect(emptyBreakdown.totalTokens).toBe(0);
    expect(emptyBreakdown.totalCostUsd).toBeNull();
    expect(emptyBreakdown.cacheHitRate).toBeNull();
    expect(emptyBreakdown.providers).toEqual([]);
    expect(emptyBreakdown.models).toEqual([]);
    expect(emptyBreakdown.topThreads).toEqual([]);

    const emptySeries = buildLedgerDailyChartSeries(empty, new Set(), "all", Date.parse("2026-12-01T00:00:00.000Z"), "UTC");
    expect(emptySeries.days).toEqual([]);
    expect(emptySeries.providers).toEqual([]);
    expect(emptySeries.daily).toEqual([]);
  });
});
