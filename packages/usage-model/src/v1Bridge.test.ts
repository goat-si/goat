import type {
  ProviderCapabilities,
  ServerProviderEntry,
  ThreadCard,
  ThreadTokenUsageSnapshot,
} from "@goat2/contracts-rs";
import {
  EnvironmentId,
  ServerProviderUsageLimits,
  USAGE_CONTRACT_VERSION,
  UsageSummary,
} from "@goat2/contracts";
import { mergeUsage } from "@goat2/shared/usageMerge";
import * as Schema from "effect/Schema";
import { describe, expect, it } from "vitest";
import {
  buildSnapshotUsageSummary,
  mapProviderUsageWindowToV1,
  providerUsageToV1Limits,
} from "./v1Bridge.ts";

const NOW = Date.parse("2026-12-01T12:00:00.000Z");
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
      auth: { status: "authenticated" },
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

describe("mapProviderUsageWindowToV1 and providerUsageToV1Limits", () => {
  it("clamps percentages, sanitizes fields, and rejects malformed windows", () => {
    expect(
      mapProviderUsageWindowToV1({
        id: "  session  ",
        kind: "session",
        label: "  5-hour  ",
        usedPercent: 145,
        resetsAt: "2026-12-01T15:00:00.000Z",
        windowDurationMins: 299.6,
        exhausted: false,
        modelIds: [" gpt-6 ", ""],
      }),
    ).toEqual({
      id: "session",
      kind: "session",
      label: "5-hour",
      usedPercent: 100,
      resetsAt: "2026-12-01T15:00:00.000Z",
      windowDurationMins: 300,
      exhausted: false,
      modelIds: ["gpt-6"],
    });

    expect(
      mapProviderUsageWindowToV1({
        id: "custom",
        kind: "unknown-kind",
        label: "Custom",
        usedPercent: -15,
        resetsAt: "not-a-date",
        windowDurationMins: -5,
      }),
    ).toEqual({
      id: "custom",
      kind: "other",
      label: "Custom",
      usedPercent: 0,
    });

    expect(
      mapProviderUsageWindowToV1({
        id: "   ",
        kind: "session",
        label: "5-hour",
        usedPercent: 50,
      }),
    ).toBeNull();

    expect(
      mapProviderUsageWindowToV1({
        id: "w1",
        kind: "session",
        label: "5-hour",
        usedPercent: Number.NaN,
      }),
    ).toBeNull();
  });

  it("maps provider usage to schema-valid ServerProviderUsageLimits and rejects mismatched instanceId", () => {
    const mismatched = makeProvider("codex", "codex", {
      usage: {
        providerInstanceId: "other",
        checkedAt: CHECKED_AT,
        windows: [{ id: "session", kind: "session", label: "5-hour", usedPercent: 20 }],
      },
    });
    expect(providerUsageToV1Limits(mismatched)).toBeNull();

    const unavailableEntry = makeProvider("opencode", "opencode", {
      usage: {
        providerInstanceId: "opencode",
        checkedAt: CHECKED_AT,
        status: "unavailable",
        windows: [],
      },
    });
    const unavailLimits = providerUsageToV1Limits(unavailableEntry);
    expect(unavailLimits).not.toBeNull();
    const decodedUnavail = Schema.decodeUnknownSync(ServerProviderUsageLimits)(unavailLimits);
    expect(decodedUnavail.unavailable).toEqual({ reason: "probeFailed" });

    const unavailableBlankDetail = makeProvider("opencode-blank", "opencode", {
      usage: {
        providerInstanceId: "opencode-blank",
        checkedAt: CHECKED_AT,
        status: "unavailable",
        statusDetail: "   \n  ",
        windows: [],
      },
    });
    const blankDetailLimits = providerUsageToV1Limits(unavailableBlankDetail);
    const decodedBlankDetail =
      Schema.decodeUnknownSync(ServerProviderUsageLimits)(blankDetailLimits);
    expect(decodedBlankDetail.unavailable).toEqual({ reason: "probeFailed" });

    const unavailableWithDetail = makeProvider("antigravity", "antigravity", {
      usage: {
        providerInstanceId: "antigravity",
        checkedAt: CHECKED_AT,
        status: "unavailable",
        statusDetail: "  agy 1.5.11 < 1.5.20 — run agy update  ",
        windows: [],
      },
    });
    const detailLimits = providerUsageToV1Limits(unavailableWithDetail);
    const decodedDetail = Schema.decodeUnknownSync(ServerProviderUsageLimits)(detailLimits);
    expect(decodedDetail.unavailable).toEqual({
      reason: "probeFailed",
      message: "agy 1.5.11 < 1.5.20 — run agy update",
    });

    const liveEntry = makeProvider("codex", "codex", {
      usage: {
        providerInstanceId: "codex",
        checkedAt: CHECKED_AT,
        windows: [
          {
            id: "session",
            kind: "session",
            label: "5-hour",
            usedPercent: 42,
            resetsAt: "2026-12-01T15:00:00.000Z",
            windowDurationMins: 300,
          },
          {
            id: "session",
            kind: "session",
            label: "Duplicate",
            usedPercent: 90,
          },
        ],
      },
    });
    const limits = providerUsageToV1Limits(liveEntry);
    const decoded = Schema.decodeUnknownSync(ServerProviderUsageLimits)(limits);
    expect(decoded.windows).toHaveLength(1);
    expect(decoded.windows[0]?.usedPercent).toBe(42);
  });
});

describe("buildSnapshotUsageSummary", () => {
  it("produces a schema-valid UsageSummary that merges cleanly through @goat2/shared/usageMerge", () => {
    const entries = [
      makeProvider("codex", "codex"),
      makeProvider("claudeAgent", "claudeAgent"),
    ];
    const cards: Record<string, ThreadCard> = {
      "t-1": makeCard(
        "t-1",
        "codex",
        "gpt-6.1-sol",
        {
          usedTokens: 45_000,
          totalProcessedTokens: 120_000,
          inputTokens: 100_000,
          cachedInputTokens: 60_000,
          outputTokens: 20_000,
          cost: { amount: 0.42, currency: "USD" },
        },
        { updatedAt: "2026-11-30T22:00:00.000Z" },
      ),
      "t-2": makeCard(
        "t-2",
        "claudeAgent",
        "claude-opus-5-5",
        {
          usedTokens: 80_000,
          totalProcessedTokens: 240_000,
          inputTokens: 200_000,
          cachedInputTokens: 150_000,
          outputTokens: 40_000,
          reasoningOutputTokens: 12_000,
        },
        { updatedAt: "2026-12-01T09:00:00.000Z" },
      ),
      "t-3": makeCard(
        "t-3",
        "codex",
        "gpt-6.1-mini",
        {
          usedTokens: 30_000,
        },
        { updatedAt: "2026-12-01T10:00:00.000Z" },
      ),
    };

    const summary = buildSnapshotUsageSummary({
      cards,
      entries,
      priceOverrides: {
        "claude-opus-5-5": {
          inputCostPerMillionTokens: 15,
          outputCostPerMillionTokens: 75,
          cacheReadCostPerMillionTokens: 1.5,
        },
      },
      now: NOW,
      hostId: "test-host",
      timeZone: "UTC",
    });

    const decoded = Schema.decodeUnknownSync(UsageSummary)(summary);
    expect(decoded.contractVersion).toBe(USAGE_CONTRACT_VERSION);
    expect(decoded.readAt).toBe("2026-12-01T12:00:00.000Z");
    expect(decoded.sinceDay).toBe("2026-11-30");
    expect(decoded.untilDay).toBe("2026-12-01");
    expect(decoded.pricing).toEqual({
      status: "unavailable",
      source: "goat2:thread-snapshots",
      fetchedAt: null,
      knownModels: 0,
    });
    expect(decoded.scanDurationMs).toBe(0);

    const merged = mergeUsage(
      [
        {
          environmentId: EnvironmentId.make("local"),
          label: "Local",
          summary: decoded,
        },
      ],
      USAGE_CONTRACT_VERSION,
    );

    expect(merged.contractMismatches).toEqual([]);
    expect(merged.totalTokens).toBe(390_000);
    expect(merged.reasoningTokens).toBe(12_000);
    expect(merged.sessions).toBe(3);
    expect(merged.records).toBe(3);
    expect(merged.costUsd).toBeCloseTo(4.395, 6);
    expect(merged.costQuality.cacheSavingsUsd).toBeCloseTo(2.025, 6);
    expect(merged.categoryCost.input).toBeCloseTo(0.75, 6);
    expect(merged.categoryCost.cacheRead).toBeCloseTo(0.225, 6);
    expect(merged.categoryCost.output).toBeCloseTo(3.0, 6);
    expect(merged.categoryCost.unsplit).toBeCloseTo(0.42, 6);
    expect(merged.daily.map((d) => d.day)).toEqual(["2026-11-30", "2026-12-01"]);
  });

  it("handles empty cards, invalid timeZone, invalid card timestamps, and unknown drivers safely", () => {
    const empty = buildSnapshotUsageSummary({
      cards: {},
      now: NOW,
      timeZone: "Not/A_Timezone",
    });
    const decodedEmpty = Schema.decodeUnknownSync(UsageSummary)(empty);
    expect(decodedEmpty.timeZone).toBe("UTC");
    expect(decodedEmpty.sinceDay).toBe("2026-12-01");
    expect(decodedEmpty.untilDay).toBe("2026-12-01");
    expect(decodedEmpty.buckets).toEqual([]);
    expect(decodedEmpty.sources).toEqual([]);

    const withInvalidDates = buildSnapshotUsageSummary({
      cards: {
        "t-bad-date": makeCard(
          "t-bad-date",
          "codex",
          "gpt-6.1-sol",
          { usedTokens: 12_345.6 },
          { updatedAt: "not-a-date" },
        ),
        "t-unknown-driver": makeCard("t-unknown-driver", "custom-engine", "foo", {
          usedTokens: 5_000,
        }),
      },
      now: NOW,
    });
    const decodedInvalid = Schema.decodeUnknownSync(UsageSummary)(withInvalidDates);
    expect(decodedInvalid.buckets).toHaveLength(1);
    expect(decodedInvalid.buckets[0]?.day).toBe("2026-12-01");
    expect(decodedInvalid.buckets[0]?.totals.uncachedInputTokens).toBe(12_346);
  });
});
