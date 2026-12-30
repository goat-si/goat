import type {
  ProviderCapabilities,
  ServerProviderEntry,
  ThreadCard,
  ThreadTokenUsageSnapshot,
} from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  aggregateThreadTokenUsage,
  priceSnapshot,
  splitSnapshotTokens,
} from "./tokens.ts";

const CHECKED_AT = "2026-12-01T11:55:00.000Z";
const EMPTY_CAPS = {} as ProviderCapabilities;

function makeProvider(
  instanceId: string,
  driver: string,
  overrides: Partial<ServerProviderEntry> = {},
): ServerProviderEntry {
  return {
    instanceId,
    driver,
    enabled: true,
    capabilities: EMPTY_CAPS,
    probe: {
      installed: true,
      version: "1.0.0",
      status: "ready",
      auth: { status: "authenticated", label: `${driver} Pro` },
      models: [],
      checkedAt: CHECKED_AT,
    },
    ...overrides,
  };
}

function makeCard(
  id: string,
  providerInstanceId: string,
  model: string,
  contextUsage?: ThreadTokenUsageSnapshot,
  extra: Partial<ThreadCard> = {},
): ThreadCard {
  return {
    id,
    kind: "thread",
    title: `Thread ${id}`,
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId,
      modelSelection: { instanceId: providerInstanceId, model },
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
    updatedAt: CHECKED_AT,
    epoch: "epoch-1",
    appliedSeq: 1,
    cardSeq: 1,
    ...(contextUsage ? { contextUsage } : {}),
    ...extra,
  };
}

describe("splitSnapshotTokens", () => {
  it("handles unsplit snapshots, negative/non-finite values, and cached > input safely", () => {
    expect(splitSnapshotTokens({ usedTokens: 50_000 })).toEqual({
      totalTokens: 50_000,
      uncachedInputTokens: 0,
      cachedInputTokens: 0,
      outputTokens: 0,
      reasoningTokens: 0,
      hasSplit: false,
    });

    expect(
      splitSnapshotTokens({
        usedTokens: Number.NaN,
        totalProcessedTokens: Number.POSITIVE_INFINITY,
        inputTokens: -10,
        cachedInputTokens: Number.NaN,
        outputTokens: -5,
        reasoningOutputTokens: Number.NEGATIVE_INFINITY,
      }),
    ).toEqual({
      totalTokens: 0,
      uncachedInputTokens: 0,
      cachedInputTokens: 0,
      outputTokens: 0,
      reasoningTokens: 0,
      hasSplit: false,
    });

    // If cached > input, uncached stays non-negative (rawInputTokens)
    expect(
      splitSnapshotTokens({
        usedTokens: 10_000,
        inputTokens: 4_000,
        cachedInputTokens: 8_000,
      }),
    ).toEqual({
      totalTokens: 10_000,
      uncachedInputTokens: 4_000,
      cachedInputTokens: 8_000,
      outputTokens: 0,
      reasoningTokens: 0,
      hasSplit: true,
    });
  });
});

describe("priceSnapshot", () => {
  it("gives price overrides precedence over provider-reported cost and never double-charges reasoning tokens", () => {
    const usage: ThreadTokenUsageSnapshot = {
      usedTokens: 80_000,
      totalProcessedTokens: 240_000,
      inputTokens: 200_000,
      cachedInputTokens: 150_000,
      outputTokens: 40_000,
      reasoningOutputTokens: 15_000,
      cost: { amount: 99.99, currency: "USD" },
    };

    const priced = priceSnapshot(usage, {
      inputCostPerMillionTokens: 15,
      outputCostPerMillionTokens: 75,
      cacheReadCostPerMillionTokens: 1.5,
    });

    // uncached input: 50k * 15 / 1e6 = 0.75
    // cache read: 150k * 1.5 / 1e6 = 0.225
    // output (reasoning included, NOT added again): 40k * 75 / 1e6 = 3.0
    // cache savings: 150k * (15 - 1.5) / 1e6 = 2.025
    expect(priced.costSource).toBe("modelPriced");
    expect(priced.costUsd).toBeCloseTo(3.975, 6);
    expect(priced.cacheSavingsUsd).toBeCloseTo(2.025, 6);
    expect(priced.categoryCostUsd?.input).toBeCloseTo(0.75, 6);
    expect(priced.categoryCostUsd?.cacheRead).toBeCloseTo(0.225, 6);
    expect(priced.categoryCostUsd?.cacheWrite).toBe(0);
    expect(priced.categoryCostUsd?.output).toBeCloseTo(3.0, 6);
  });

  it("falls back to input rate when cacheReadCostPerMillionTokens is omitted", () => {
    const usage: ThreadTokenUsageSnapshot = {
      usedTokens: 100_000,
      inputTokens: 100_000,
      cachedInputTokens: 60_000,
      outputTokens: 20_000,
    };
    const priced = priceSnapshot(usage, {
      inputCostPerMillionTokens: 10,
      outputCostPerMillionTokens: 30,
    });

    // (40k * 10 + 60k * 10 + 20k * 30) / 1e6 = 0.4 + 0.6 + 0.6 = 1.6
    expect(priced.costSource).toBe("modelPriced");
    expect(priced.costUsd).toBeCloseTo(1.6, 6);
    expect(priced.cacheSavingsUsd).toBe(0);
  });

  it("uses providerReported USD cost when no override is supplied and rejects non-USD or negative", () => {
    const usd = priceSnapshot({
      usedTokens: 10_000,
      cost: { amount: 0.42, currency: "usd" },
    });
    expect(usd).toEqual({
      costUsd: 0.42,
      cacheSavingsUsd: 0,
      costSource: "providerReported",
      categoryCostUsd: null,
    });

    const eur = priceSnapshot({
      usedTokens: 10_000,
      cost: { amount: 0.42, currency: "EUR" },
    });
    expect(eur).toEqual({
      costUsd: null,
      cacheSavingsUsd: 0,
      costSource: "unpriced",
      categoryCostUsd: null,
    });

    const neg = priceSnapshot({
      usedTokens: 10_000,
      cost: { amount: -1, currency: "USD" },
    });
    expect(neg.costSource).toBe("unpriced");
    expect(neg.costUsd).toBeNull();
  });

  it("divides tokens by 1_000_000 before multiplying and returns unpriced on overflow", () => {
    const hugeRate = {
      inputCostPerMillionTokens: 1e305,
      outputCostPerMillionTokens: 1e305,
    };

    // 1_000_000 / 1_000_000 * 1e305 = 1e305 (finite!)
    const finiteResult = priceSnapshot({ usedTokens: 1_000_000 }, hugeRate);
    expect(finiteResult.costSource).toBe("modelPriced");
    expect(finiteResult.costUsd).toBe(1e305);
    expect(finiteResult.categoryCostUsd).toBeNull();

    // 1e12 / 1e6 * 1e305 = 1e311 -> Infinity -> must return unpriced
    const overflowResult = priceSnapshot(
      {
        usedTokens: 1e12,
        totalProcessedTokens: 1e12,
        inputTokens: 1e12,
        outputTokens: 1e12,
      },
      hugeRate,
    );
    expect(overflowResult).toEqual({
      costUsd: null,
      cacheSavingsUsd: 0,
      costSource: "unpriced",
      categoryCostUsd: null,
    });
  });
});

describe("aggregateThreadTokenUsage", () => {
  it("guards prototype-property model and driver names and prevents overflow on huge costs", () => {
    const entries = [makeProvider("inst-proto", "toString")];
    const cards: Record<string, ThreadCard> = {
      "t-proto": makeCard("t-proto", "inst-proto", "constructor", {
        usedTokens: 10_000,
        totalProcessedTokens: 10_000,
      }),
      "t-huge-1": makeCard("t-huge-1", "codex", "gpt-6.1-sol", {
        usedTokens: 1_000_000,
        cost: { amount: 1e308, currency: "USD" },
      }),
      "t-huge-2": makeCard("t-huge-2", "codex", "gpt-6.1-sol", {
        usedTokens: 1_000_000,
        cost: { amount: 1e308, currency: "USD" },
      }),
    };

    const breakdown = aggregateThreadTokenUsage(cards, entries, {});
    expect(breakdown.totalCostUsd).toBeNull();
    expect(breakdown.costSource).toBe("unpriced");
    expect(breakdown.models.find((m) => m.model === "gpt-6.1-sol")?.costUsd).toBeNull();
    expect(breakdown.models.find((m) => m.model === "constructor")?.costUsd).toBeNull();
    expect(breakdown.providers.find((p) => p.driver === "codex")?.costUsd).toBeNull();
  });

  it("sorts equal-token threads deterministically when updatedAt timestamps are invalid", () => {
    const entries = [makeProvider("codex", "codex")];
    const cards: Record<string, ThreadCard> = {
      "t-b": makeCard("t-b", "codex", "gpt-6.1-sol", { usedTokens: 10_000 }, { updatedAt: "bad" }),
      "t-a": makeCard("t-a", "codex", "gpt-6.1-sol", { usedTokens: 10_000 }, { updatedAt: "" }),
      "t-c": makeCard(
        "t-c",
        "codex",
        "gpt-6.1-sol",
        { usedTokens: 10_000 },
        { updatedAt: "2026-12-01T11:00:00.000Z" },
      ),
    };
    const breakdown = aggregateThreadTokenUsage(cards, entries, {});
    expect(breakdown.topThreads.map((t) => t.threadId)).toEqual(["t-c", "t-a", "t-b"]);
  });
});
