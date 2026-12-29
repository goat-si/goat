import { describe, expect, it } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import type { UsageProviderKind } from "@goat2/contracts";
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

  it("derives a true 90d bucket excluding data older than 90 days when quarter90d is absent on the snapshot", () => {
    const recentAgg = makeAgg({
      eventCount: 2,
      inputTokens: 40_000,
      cacheReadTokens: 60_000,
      outputTokens: 20_000,
      totalTokens: 120_000,
      estimatedCostUsd: 0.6,
      effectiveCostUsd: 0.6,
      pricedEventCount: 2,
    });
    const midWindowAgg = makeAgg({
      eventCount: 3,
      inputTokens: 100_000,
      cacheReadTokens: 150_000,
      outputTokens: 50_000,
      totalTokens: 300_000,
      reportedCostUsd: 1.5,
      estimatedCostUsd: 0,
      effectiveCostUsd: 1.5,
      pricedEventCount: 3,
    });
    const boundary90dAgg = makeAgg({
      eventCount: 1,
      inputTokens: 25_000,
      cacheReadTokens: 0,
      outputTokens: 15_000,
      totalTokens: 40_000,
      estimatedCostUsd: 0.2,
      effectiveCostUsd: 0.2,
      pricedEventCount: 1,
    });
    const staleAgg = makeAgg({
      eventCount: 5,
      inputTokens: 500_000,
      cacheReadTokens: 400_000,
      outputTokens: 100_000,
      totalTokens: 1_000_000,
      estimatedCostUsd: 9.0,
      effectiveCostUsd: 9.0,
      pricedEventCount: 5,
    });

    const month30d: UsageLedgerBucket = {
      window: "month30d",
      totals: recentAgg,
      byProvider: [{ provider: "codex", aggregate: recentAgg }],
      byModel: [{ provider: "codex", model: "gpt-6.1-sol", aggregate: recentAgg }],
      byDay: [{ day: "2026-11-21", provider: "codex", aggregate: recentAgg }],
      bySession: [
        {
          provider: "codex",
          sessionId: "sess-10d",
          models: ["gpt-6.1-sol"],
          firstSeen: "2026-11-21T09:00:00.000Z",
          lastSeen: "2026-11-21T10:00:00.000Z",
          aggregate: recentAgg,
        },
      ],
    };

    const allTotals = makeAgg({
      eventCount: 11,
      inputTokens: 665_000,
      cacheReadTokens: 610_000,
      outputTokens: 185_000,
      totalTokens: 1_460_000,
      reportedCostUsd: 1.5,
      estimatedCostUsd: 9.8,
      effectiveCostUsd: 11.3,
      pricedEventCount: 11,
    });

    const snapshotWithoutQuarter90d: UsageLedgerSnapshot = {
      generatedAt: "2026-12-01T12:00:00.000Z",
      today: emptyBucket("today"),
      week7d: emptyBucket("week7d"),
      month30d,
      all: {
        window: "all",
        totals: allTotals,
        byProvider: [
          {
            provider: "codex",
            aggregate: makeAgg({
              eventCount: 8,
              inputTokens: 565_000,
              cacheReadTokens: 460_000,
              outputTokens: 135_000,
              totalTokens: 1_160_000,
              estimatedCostUsd: 9.8,
              effectiveCostUsd: 9.8,
              pricedEventCount: 8,
            }),
          },
          { provider: "claude", aggregate: midWindowAgg },
        ],
        byModel: [
          {
            provider: "codex",
            model: "gpt-6.1-sol",
            aggregate: makeAgg({
              eventCount: 8,
              inputTokens: 565_000,
              cacheReadTokens: 460_000,
              outputTokens: 135_000,
              totalTokens: 1_160_000,
              estimatedCostUsd: 9.8,
              effectiveCostUsd: 9.8,
              pricedEventCount: 8,
            }),
          },
          { provider: "claude", model: "claude-opus-4-6", aggregate: midWindowAgg },
        ],
        byDay: [
          { day: "2026-08-03", provider: "codex", aggregate: staleAgg }, // 120 days old -> excluded from 90d
          { day: "2026-09-02", provider: "codex", aggregate: boundary90dAgg }, // exactly 90 days old -> included
          { day: "2026-10-17", provider: "claude", aggregate: midWindowAgg }, // 45 days old -> in 90d, not 30d
          { day: "2026-11-21", provider: "codex", aggregate: recentAgg }, // 10 days old -> in 30d and 90d
        ],
        bySession: [
          {
            provider: "codex",
            sessionId: "sess-120d",
            models: ["gpt-6.1-sol"],
            firstSeen: "2026-08-03T08:00:00.000Z",
            lastSeen: "2026-08-03T09:00:00.000Z",
            aggregate: staleAgg,
          },
          {
            provider: "codex",
            sessionId: "sess-90d",
            models: ["gpt-6.1-sol"],
            firstSeen: "2026-09-02T12:00:00.000Z",
            lastSeen: "2026-09-02T12:30:00.000Z",
            aggregate: boundary90dAgg,
          },
          {
            provider: "claude",
            sessionId: "sess-45d",
            models: ["claude-opus-4-6"],
            firstSeen: "2026-10-17T10:00:00.000Z",
            lastSeen: "2026-10-17T11:00:00.000Z",
            aggregate: midWindowAgg,
          },
          {
            provider: "codex",
            sessionId: "sess-10d",
            models: ["gpt-6.1-sol"],
            firstSeen: "2026-11-21T09:00:00.000Z",
            lastSeen: "2026-11-21T10:00:00.000Z",
            aggregate: recentAgg,
          },
        ],
      },
    };

    const bucket30d = selectLedgerBucket(snapshotWithoutQuarter90d, "30d");
    const bucket90d = selectLedgerBucket(snapshotWithoutQuarter90d, "90d");
    const bucketAll = selectLedgerBucket(snapshotWithoutQuarter90d, "all");

    expect(bucket90d.window).toBe("quarter90d");
    // Data between 31 and 90 days is in 90d, not 30d; data older than 90 days is only in all.
    expect(bucket30d.totals.totalTokens).toBe(120_000);
    expect(bucket90d.totals.totalTokens).toBe(460_000);
    expect(bucketAll.totals.totalTokens).toBe(1_460_000);
    expect(bucket90d.byDay.map((row) => row.day)).toEqual(["2026-09-02", "2026-10-17", "2026-11-21"]);
    expect(bucket90d.bySession.map((row) => row.sessionId)).toEqual(["sess-90d", "sess-45d", "sess-10d"]);

    const breakdown90d = aggregateLedgerBucket({ bucket: bucket90d });
    expect(breakdown90d.totalTokens).toBe(460_000);
    expect(breakdown90d.totalCostUsd).toBeCloseTo(2.3, 6);
    expect(breakdown90d.sessionCount).toBe(3);
    expect(breakdown90d.models.map((m) => m.model)).toEqual(["claude-opus-4-6", "gpt-6.1-sol"]);

    const breakdownAll = aggregateLedgerBucket({ bucket: bucketAll });
    expect(breakdownAll.totalTokens).toBe(1_460_000);
  });

  it("excludes untimestamped all-time totals when deriving 90d without byDay or bySession rows", () => {
    const recentAgg = makeAgg({ totalTokens: 50_000, estimatedCostUsd: 0.25, effectiveCostUsd: 0.25 });
    const allOnlyAgg = makeAgg({ totalTokens: 900_000, estimatedCostUsd: 4.5, effectiveCostUsd: 4.5 });
    const snap: UsageLedgerSnapshot = {
      generatedAt: "2026-12-01T12:00:00.000Z",
      today: emptyBucket("today"),
      week7d: emptyBucket("week7d"),
      month30d: {
        window: "month30d",
        totals: recentAgg,
        byProvider: [{ provider: "codex", aggregate: recentAgg }],
        byModel: [{ provider: "codex", model: "gpt-6.1-sol", aggregate: recentAgg }],
        byDay: [],
        bySession: [],
      },
      all: {
        window: "all",
        totals: allOnlyAgg,
        byProvider: [{ provider: "codex", aggregate: allOnlyAgg }],
        byModel: [{ provider: "codex", model: "gpt-6.1-sol", aggregate: allOnlyAgg }],
        byDay: [],
        bySession: [],
      },
    };

    const bucket90d = selectLedgerBucket(snap, "90d");
    expect(bucket90d.window).toBe("quarter90d");
    expect(bucket90d.totals.totalTokens).toBe(50_000);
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

  it("labels retired providers in usage history", () => {
    const bucket = { ...emptyBucket("week7d"), byProvider: [
      { provider: "cursor" as const, aggregate: makeAgg({ totalTokens: 20 }) },
      { provider: "gemini" as const, aggregate: makeAgg({ totalTokens: 10 }) },
    ] };
    expect(aggregateLedgerBucket({ bucket }).providers.map(({ label }) => label)).toEqual(["Cursor", "Gemini CLI"]);
  });

  it("aggregates a ledger bucket, matches live cards, and filters hidden providers consistently", () => {
    const snap = sampleSnapshot();
    const cards = {
      "t-live": { ...makeCard("t-live", "Active Codex thread"), engineRef: { driver: "codex" as const, id: "t-live" } },
    };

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

  it("joins a CLI session to a GOAT thread only through that thread's own engine session on this machine", () => {
    const snap = sampleSnapshot();
    const rowFor = (cards: Record<string, ThreadCard>) =>
      aggregateLedgerBucket({ bucket: snap.week7d, cards }).topThreads.find((row) => row.model === "gpt-6.1-sol");

    // A card whose key equals the session id but whose engine never ran it proves nothing.
    expect(rowFor({ "t-live": makeCard("t-live", "Unrelated") })).toMatchObject({ isCliSession: true, title: "t-live" });
    // Wrong provider: a Claude session id that happens to match is not the Codex session.
    expect(
      rowFor({ a: { ...makeCard("a", "Claude thread"), engineRef: { driver: "claudeAgent", id: "t-live" } } }),
    ).toMatchObject({ isCliSession: true });
    // A card relayed from another machine never joins this machine's history.
    expect(
      rowFor({
        r: { ...makeCard("r", "Remote thread"), engineRef: { driver: "codex", id: "t-live" }, machine: { nodeId: "n2", name: "mini" } },
      }),
    ).toMatchObject({ isCliSession: true });
    // Two threads claiming the same engine session stay ambiguous (v1 CodexUsageHistory.ts:91-95 @ 916b5ccc1b2).
    const claimed = { ...makeCard("b", "B"), engineRef: { driver: "codex" as const, id: "t-live" } };
    expect(rowFor({ b: claimed, c: { ...claimed, id: "c", title: "C" } })).toMatchObject({ isCliSession: true });
    // The thread's own session joins under its id and title.
    expect(rowFor({ b: claimed })).toMatchObject({ isCliSession: false, threadId: "b", title: "B" });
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

  it("anchors today and rolling ranges to observed host days when browser timezone differs by a calendar day", () => {
    const snap = sampleSnapshot();
    // Host reported 2026-12-01 in today.byDay, while browser in KST is already on 2026-12-02.
    const nextDayKstMs = Date.parse("2026-12-01T16:00:00.000Z"); // 2026-12-02 01:00 Asia/Seoul
    const todaySeries = buildLedgerDailyChartSeries(
      snap.today,
      new Set(),
      "today",
      nextDayKstMs,
      "Asia/Seoul",
    );
    expect(todaySeries.days).toEqual(["2026-12-01"]);
    expect(todaySeries.daily[0]?.totalTokens).toBe(600_000);

    // Host in ahead TZ reported 2026-12-01 while browser in PST is still on 2026-11-30.
    const prevDayPstMs = Date.parse("2026-12-01T05:00:00.000Z"); // 2026-11-30 21:00 America/Los_Angeles
    const weekSeries = buildLedgerDailyChartSeries(
      snap.week7d,
      new Set(),
      "7d",
      prevDayPstMs,
      "America/Los_Angeles",
    );
    expect(weekSeries.days[weekSeries.days.length - 1]).toBe("2026-12-01");
    expect(weekSeries.daily[weekSeries.daily.length - 1]?.totalTokens).toBe(600_000);

    // Persisted/cached snapshot whose byDay rows are older than browser nowMs never clips to all zeroes.
    const staleWeek = buildLedgerDailyChartSeries(
      snap.week7d,
      new Set(),
      "7d",
      Date.parse("2026-12-20T12:00:00.000Z"),
      "UTC",
    );
    expect(staleWeek.days[staleWeek.days.length - 1]).toBe("2026-12-01");
    expect(staleWeek.daily[staleWeek.daily.length - 1]?.totalTokens).toBe(600_000);
  });

  it("normalizes and labels aside, acpRegistry, fx, claudeCloud, and devinCloud usage ledger rows", () => {
    expect(ledgerProviderToDriver("aside")).toBe("aside");
    expect(ledgerProviderToDriver("acp")).toBe("acpRegistry");
    expect(ledgerProviderToDriver("acpRegistry")).toBe("acpRegistry");
    expect(ledgerProviderToDriver("acp-registry")).toBe("acpRegistry");
    expect(ledgerProviderToDriver("claudeCloud")).toBe("claudeCloud");
    expect(ledgerProviderToDriver("devinCloud")).toBe("devinCloud");
    expect(ledgerProviderToDriver("devin")).toBe("devinCloud");
    expect(ledgerProviderToDriver("fx")).toBe("fx");

    const bucket: UsageLedgerBucket = {
      window: "week7d",
      totals: makeAgg({ inputTokens: 300, outputTokens: 100 }),
      byProvider: [
        { provider: "aside", aggregate: makeAgg({ inputTokens: 100, outputTokens: 50 }) },
        { provider: "acp", aggregate: makeAgg({ inputTokens: 200, outputTokens: 50 }) },
      ],
      byModel: [
        { provider: "aside", model: "aside-default", aggregate: makeAgg({ inputTokens: 100, outputTokens: 50 }) },
        { provider: "acp", model: "kimi-k2", aggregate: makeAgg({ inputTokens: 200, outputTokens: 50 }) },
      ],
      byDay: [],
      bySession: [],
    };
    const breakdown = aggregateLedgerBucket({ bucket });
    expect(breakdown.providers.map((p) => [p.driver, p.label])).toEqual([
      ["acpRegistry", "ACP Registry"],
      ["aside", "Aside"],
    ]);
  });
});
