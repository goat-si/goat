import { expect, it } from "@effect/vitest";
import {
  EnvironmentId,
  ProviderInstanceId,
  ProviderSetupError,
  USAGE_CONTRACT_VERSION,
  UsageDay,
  UsagePricing,
  UsageReadError,
  UsageSummary,
  WS_METHODS,
} from "@goat2/contracts";
import { mergeUsage } from "@goat2/shared/usageMerge";
import type {
  ProviderCapabilities,
  ServerProviderEntry,
  ThreadCard,
  ThreadTokenUsageSnapshot,
  UsageLedgerSnapshot,
} from "@goat2/contracts-rs";
import { aggregateThreadTokenUsage } from "@goat2/usage-model";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";
import { Goat2PenConnectionTarget, type PreparedConnection } from "../connection/model.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { buildUsageSummaryFromLedgerSnapshot } from "./usageMethods.ts";
import { makeGoat2Wire } from "./wire.ts";

const CHECKED_AT = "2026-12-01T12:00:00.000Z";
const EMPTY_CAPS = {} as ProviderCapabilities;

function makePrepared(): PreparedConnection {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  return {
    environmentId: target.environmentId,
    label: target.label,
    target,
    httpBaseUrl: "http://pen.invalid",
    socketUrl: "ws://pen.invalid/ws",
    httpAuthorization: null,
  };
}

function makeProviderEntry(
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
      cwd: "/repo",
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

const DEFAULT_USAGE_INPUT = {
  sinceDay: UsageDay.make("2026-11-01"),
  untilDay: UsageDay.make("2026-12-01"),
  timeZone: "UTC",
  provisional: true,
};

it("reads usage summary over session.client, unsubscribes both streams, and matches aggregateThreadTokenUsage via mergeUsage", async () => {
  const entries: ServerProviderEntry[] = [
    makeProviderEntry("codex-primary", "codex"),
    makeProviderEntry("claude-team", "claudeAgent"),
  ];
  const cardCodex1 = makeCard(
    "thr_1",
    "codex-primary",
    "gpt-5.4",
    {
      usedTokens: 1_500,
      totalProcessedTokens: 1_500,
      inputTokens: 1_000,
      cachedInputTokens: 400,
      outputTokens: 500,
      reasoningOutputTokens: 120,
      cost: { amount: 0.25, currency: "USD" },
    },
    { cardSeq: 1, updatedAt: "2026-12-01T10:00:00.000Z" },
  );
  const cardCodex2 = makeCard(
    "thr_2",
    "codex-primary",
    "gpt-5.4",
    {
      usedTokens: 800,
      totalProcessedTokens: 800,
      inputTokens: 500,
      cachedInputTokens: 100,
      outputTokens: 300,
      reasoningOutputTokens: 50,
      cost: { amount: 0.15, currency: "USD" },
    },
    { cardSeq: 2, updatedAt: "2026-12-01T11:00:00.000Z" },
  );
  const cardClaude = makeCard(
    "thr_3",
    "claude-team",
    "claude-opus-4-6",
    {
      usedTokens: 2_000,
      totalProcessedTokens: 2_000,
      inputTokens: 1_200,
      cachedInputTokens: 600,
      outputTokens: 800,
      cost: { amount: 0.6, currency: "USD" },
    },
    { cardSeq: 3, updatedAt: "2026-12-01T11:30:00.000Z" },
  );

  let providersSubId = "";
  let cardsSubId = "";
  const host = makeHostDouble({
    onSend(frame, { push }) {
      if (frame.type === "subscribe_providers") {
        providersSubId = frame.subId;
        push({ type: "providers", subId: frame.subId, providers: entries });
      } else if (frame.type === "subscribe_cards") {
        cardsSubId = frame.subId;
        push({ type: "card_changed", subId: frame.subId, card: cardCodex1 });
        push({ type: "card_changed", subId: frame.subId, card: cardCodex2 });
        push({ type: "card_changed", subId: frame.subId, card: cardClaude });
        push({
          type: "cards_caught_up",
          subId: frame.subId,
          cursor: { epoch: "epoch-1", cardSeq: 3 },
        });
      }
    },
  });

  const summary = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
          recordIdentity: false,
        });
        return yield* session.client[WS_METHODS.serverGetUsageSummary](DEFAULT_USAGE_INPUT);
      }),
    ),
  );

  // Validates against UsageSummary schema and reports thread-snapshot pricing without refreshing flags.
  const decoded = Schema.decodeUnknownSync(UsageSummary)(summary);
  expect(decoded.pricing).toEqual({
    status: "unavailable",
    source: "goat2:thread-snapshots",
    fetchedAt: null,
    knownModels: 0,
  });
  expect(decoded.sources.some((source) => source.refreshing === true)).toBe(false);

  // Both subscriptions must have sent unsubscribe frames right after completion.
  expect(providersSubId).not.toBe("");
  expect(cardsSubId).not.toBe("");
  const unsubscribedIds = host.sent
    .filter((frame) => frame.type === "unsubscribe")
    .map((frame) => frame.subId);
  expect(unsubscribedIds).toContain(providersSubId);
  expect(unsubscribedIds).toContain(cardsSubId);

  // Parity check: mergeUsage over returned summary matches aggregateThreadTokenUsage directly.
  const cardsRecord = {
    [cardCodex1.id]: cardCodex1,
    [cardCodex2.id]: cardCodex2,
    [cardClaude.id]: cardClaude,
  };
  const expected = aggregateThreadTokenUsage(cardsRecord, entries);
  const merged = mergeUsage(
    [{ environmentId: EnvironmentId.make("machine"), label: "Machine", summary: decoded }],
    USAGE_CONTRACT_VERSION,
  );

  expect(merged.totalTokens).toBe(expected.totalTokens);
  expect(merged.uncachedInputTokens).toBe(expected.totalUncachedInputTokens);
  expect(merged.cachedInputTokens).toBe(expected.totalCachedInputTokens);
  expect(merged.outputTokens).toBe(expected.totalOutputTokens);
  expect(merged.reasoningTokens).toBe(expected.totalReasoningTokens);
  expect(merged.costUsd).toBeCloseTo(expected.totalCostUsd ?? 0, 10);
  expect(merged.sessions).toBe(expected.threadCount);
  const sortByProvider = <T extends { readonly provider: string | null }>(rows: readonly T[]) =>
    [...rows].sort((a, b) => (a.provider ?? "").localeCompare(b.provider ?? ""));
  const sortByModel = <T extends { readonly provider: string | null; readonly model: string }>(
    rows: readonly T[],
  ) =>
    [...rows].sort(
      (a, b) =>
        (a.provider ?? "").localeCompare(b.provider ?? "") || a.model.localeCompare(b.model),
    );

  expect(
    sortByProvider(
      merged.providers.map((p) => ({
        provider: p.provider,
        tokens: p.totalTokens,
        costUsd: Number(p.costUsd.toFixed(6)),
        sessions: p.sessions,
      })),
    ),
  ).toEqual(
    sortByProvider(
      expected.providers.map((p) => ({
        provider: p.providerKind,
        tokens: p.tokens,
        costUsd: Number((p.costUsd ?? 0).toFixed(6)),
        sessions: p.threadCount,
      })),
    ),
  );
  expect(
    sortByModel(
      merged.models.map((m) => ({
        provider: m.provider,
        model: m.model,
        tokens: m.totalTokens,
        costUsd: Number(m.costUsd.toFixed(6)),
      })),
    ),
  ).toEqual(
    sortByModel(
      expected.models.map((m) => ({
        provider: m.providerKind,
        model: m.model,
        tokens: m.totalTokens,
        costUsd: Number((m.costUsd ?? 0).toFixed(6)),
      })),
    ),
  );
});

it("respects cards_reset, card_removed, cardSeq monotonicity, and remote machine filtering", async () => {
  const staleBeforeReset = makeCard(
    "thr_reset",
    "codex",
    "gpt-5.4",
    { usedTokens: 9_999, totalProcessedTokens: 9_999, inputTokens: 9_000, outputTokens: 999 },
    { cardSeq: 1 },
  );
  const keptNewer = makeCard(
    "thr_keep",
    "codex",
    "gpt-5.4",
    { usedTokens: 700, totalProcessedTokens: 700, inputTokens: 500, outputTokens: 200 },
    { cardSeq: 5 },
  );
  const staleLowerSeq = makeCard(
    "thr_keep",
    "codex",
    "gpt-5.4",
    { usedTokens: 100, totalProcessedTokens: 100, inputTokens: 80, outputTokens: 20 },
    { cardSeq: 3 },
  );
  const replacedSameSeq = makeCard(
    "thr_keep",
    "codex",
    "gpt-5.4",
    { usedTokens: 900, totalProcessedTokens: 900, inputTokens: 600, outputTokens: 300 },
    { cardSeq: 5 },
  );
  const removedCard = makeCard(
    "thr_removed",
    "codex",
    "gpt-5.4",
    { usedTokens: 400, totalProcessedTokens: 400, inputTokens: 300, outputTokens: 100 },
    { cardSeq: 6 },
  );
  const remoteMachine = { nodeId: "remote-node", name: "Remote Box" };
  const remoteCard = makeCard(
    "thr_remote",
    "codex",
    "gpt-5.4",
    { usedTokens: 5_000, totalProcessedTokens: 5_000, inputTokens: 4_000, outputTokens: 1_000 },
    { cardSeq: 7, machine: remoteMachine },
  );

  const host = makeHostDouble({
    onSend(frame, { push }) {
      if (frame.type === "subscribe_providers") {
        push({
          type: "providers",
          subId: frame.subId,
          providers: [makeProviderEntry("codex", "codex")],
        });
      } else if (frame.type === "subscribe_cards") {
        push({ type: "card_changed", subId: frame.subId, card: staleBeforeReset });
        // Local reset clears previous local cards.
        push({ type: "cards_reset", subId: frame.subId });
        push({ type: "card_changed", subId: frame.subId, card: keptNewer });
        // Strictly older cardSeq is ignored.
        push({ type: "card_changed", subId: frame.subId, card: staleLowerSeq });
        // Same cardSeq republish updates the card.
        push({ type: "card_changed", subId: frame.subId, card: replacedSameSeq });
        // Remote machine reset and removal must not affect local cards.
        push({ type: "cards_reset", subId: frame.subId, machine: remoteMachine });
        push({
          type: "card_removed",
          subId: frame.subId,
          threadId: "thr_keep",
          machine: remoteMachine,
        });
        // Remote card is ignored.
        push({ type: "card_changed", subId: frame.subId, card: remoteCard });
        // Local card added then removed.
        push({ type: "card_changed", subId: frame.subId, card: removedCard });
        push({ type: "card_removed", subId: frame.subId, threadId: "thr_removed" });
        push({
          type: "cards_caught_up",
          subId: frame.subId,
          cursor: { epoch: "epoch-1", cardSeq: 7 },
        });
      }
    },
  });

  const summary = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
          recordIdentity: false,
        });
        return yield* session.client[WS_METHODS.serverGetUsageSummary](DEFAULT_USAGE_INPUT);
      }),
    ),
  );

  expect(summary.buckets).toHaveLength(1);
  expect(summary.buckets[0]?.totals).toEqual({
    uncachedInputTokens: 600,
    cachedInputTokens: 0,
    cacheCreationTokens: 0,
    outputTokens: 300,
    reasoningTokens: 0,
  });
  expect(summary.buckets[0]?.sessions).toBe(1);
});

it("caps hung providers and cards subscriptions with timeouts, closes both subscriptions, and returns cleanly", async () => {
  const partialCard = makeCard(
    "thr_partial",
    "codex",
    "gpt-5.4",
    { usedTokens: 350, totalProcessedTokens: 350, inputTokens: 200, outputTokens: 150 },
    { cardSeq: 1 },
  );
  let providersSubId = "";
  let cardsSubId = "";
  let markBothSubscribed: (() => void) | undefined;
  const bothSubscribed = new Promise<void>((resolve) => {
    markBothSubscribed = resolve;
  });

  const host = makeHostDouble({
    onSend(frame, { push }) {
      if (frame.type === "subscribe_providers") {
        providersSubId = frame.subId;
        if (providersSubId && cardsSubId) markBothSubscribed?.();
        // Never send a providers frame.
      } else if (frame.type === "subscribe_cards") {
        cardsSubId = frame.subId;
        // Send one card but never send cards_caught_up.
        push({ type: "card_changed", subId: frame.subId, card: partialCard });
        if (providersSubId && cardsSubId) markBothSubscribed?.();
      }
    },
  });

  const summary = await Effect.runPromise(
    Effect.gen(function* () {
      const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
        recordIdentity: false,
      });
      yield* session.ready;
      const fiber = yield* Effect.forkChild(
        session.client[WS_METHODS.serverGetUsageSummary](DEFAULT_USAGE_INPUT),
      );

      yield* Effect.promise(() => bothSubscribed);
      yield* TestClock.adjust("0 millis");
      expect(providersSubId).not.toBe("");
      expect(cardsSubId).not.toBe("");

      // Trigger the 3s providers timeout first.
      yield* TestClock.adjust("3 seconds");
      expect(
        host.sent.some((frame) => frame.type === "unsubscribe" && frame.subId === providersSubId),
      ).toBe(true);

      // Trigger the 5s cards timeout (+2s more).
      yield* TestClock.adjust("2 seconds");
      return yield* Fiber.join(fiber);
    }).pipe(Effect.scoped, Effect.provide(TestClock.layer())),
  );

  expect(
    host.sent.some((frame) => frame.type === "unsubscribe" && frame.subId === cardsSubId),
  ).toBe(true);
  expect(summary.pricing.source).toBe("goat2:thread-snapshots");
  expect(summary.buckets).toHaveLength(1);
  expect(summary.buckets[0]?.provider).toBe("codex");
  expect(summary.buckets[0]?.totals.uncachedInputTokens).toBe(200);
  expect(summary.buckets[0]?.totals.outputTokens).toBe(150);
  expect(summary.sources).toHaveLength(1);
  expect(summary.sources[0]?.status).toBe("partial");
  expect(summary.sources[0]?.message).toContain("Timed out");
});

it("degrades cleanly when subscribe_providers is refused and fails with UsageReadError when subscribe_cards is refused", async () => {
  const inferredCard = makeCard(
    "thr_infer",
    "codex-work",
    "gpt-5.4",
    { usedTokens: 450, totalProcessedTokens: 450, inputTokens: 300, outputTokens: 150 },
    { cardSeq: 1 },
  );
  const providersRefusedHost = makeHostDouble({
    onSend(frame, { push }) {
      if (frame.type === "subscribe_providers") {
        push({
          type: "error",
          subId: frame.subId,
          code: "unsupported",
          message: "providers feed unavailable",
        });
      } else if (frame.type === "subscribe_cards") {
        push({ type: "card_changed", subId: frame.subId, card: inferredCard });
        push({
          type: "cards_caught_up",
          subId: frame.subId,
          cursor: { epoch: "epoch-1", cardSeq: 1 },
        });
      }
    },
  });

  const degraded = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), providersRefusedHost.socket, {
          recordIdentity: false,
        });
        return yield* session.client[WS_METHODS.serverGetUsageSummary](DEFAULT_USAGE_INPUT);
      }),
    ),
  );
  expect(degraded.buckets).toHaveLength(1);
  expect(degraded.buckets[0]?.provider).toBe("codex");

  const cardsRefusedHost = makeHostDouble({
    onSend(frame, { push }) {
      if (frame.type === "subscribe_providers") {
        push({ type: "providers", subId: frame.subId, providers: [] });
      } else if (frame.type === "subscribe_cards") {
        push({
          type: "error",
          subId: frame.subId,
          code: "forbidden",
          message: "cards access denied",
        });
      }
    },
  });

  const error = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), cardsRefusedHost.socket, {
          recordIdentity: false,
        });
        return yield* Effect.flip(
          session.client[WS_METHODS.serverGetUsageSummary](DEFAULT_USAGE_INPUT),
        );
      }),
    ),
  );
  expect(error).toBeInstanceOf(UsageReadError);
  if (error instanceof UsageReadError) {
    expect(error.reason).toBe("scanFailed");
    expect(error.detail).toContain("cards access denied");
  }
});

it("forwards serverRefreshProviders with optional fields and maps command errors to ProviderSetupError", async () => {
  const host = makeHostDouble({
    command(frame) {
      if (frame.type === "refresh_providers" && frame.instanceId === "bad-provider") {
        return {
          type: "command_result",
          ok: false,
          error: {
            code: "timeout",
            reason: "probe_failed",
            message: "provider probe timed out",
            retryable: true,
          },
        };
      }
      return { type: "command_result", ok: true };
    },
  });

  const result = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
          recordIdentity: false,
        });
        const allRefresh = yield* session.client[WS_METHODS.serverRefreshProviders]({});
        const scopedRefresh = yield* session.client[WS_METHODS.serverRefreshProviders]({
          instanceId: ProviderInstanceId.make("codex"),
          refreshModels: true,
        });
        const failedRefresh = yield* Effect.flip(
          session.client[WS_METHODS.serverRefreshProviders]({
            instanceId: ProviderInstanceId.make("bad-provider"),
          }),
        );
        return { allRefresh, scopedRefresh, failedRefresh };
      }),
    ),
  );

  expect(result.allRefresh).toEqual({ providers: [] });
  expect(result.scopedRefresh).toEqual({ providers: [] });
  expect(result.failedRefresh).toBeInstanceOf(ProviderSetupError);
  if (result.failedRefresh instanceof ProviderSetupError) {
    expect(result.failedRefresh.instanceId).toBe("bad-provider");
    expect(result.failedRefresh.operation).toBe("refresh");
    expect(result.failedRefresh.detail).toContain("provider probe timed out");
  }

  const refreshFrames = host.sent.filter((frame) => frame.type === "refresh_providers");
  expect(refreshFrames).toHaveLength(3);
  expect(refreshFrames[0]).not.toHaveProperty("instanceId");
  expect(refreshFrames[0]).not.toHaveProperty("refreshModels");
  expect(refreshFrames[1]).toMatchObject({
    type: "refresh_providers",
    instanceId: "codex",
    refreshModels: true,
  });
});

it("forwards the composer's workspace refresh cwd so the host scans that checkout", async () => {
  const host = makeHostDouble({ command: () => ({ type: "command_result", ok: true }) });
  await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
          recordIdentity: false,
        });
        yield* session.client[WS_METHODS.serverRefreshProviders]({
          instanceId: ProviderInstanceId.make("codex"),
          cwd: "/repo/app",
        });
      }),
    ),
  );
  const refreshFrames = host.sent.filter((frame) => frame.type === "refresh_providers");
  expect(refreshFrames).toEqual([
    expect.objectContaining({ type: "refresh_providers", instanceId: "codex", cwd: "/repo/app" }),
  ]);
});


it("handles serverRefreshUsageRates as a valid UsagePricing no-op without sending wire frames", async () => {
  const host = makeHostDouble();
  const pricing = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
          recordIdentity: false,
        });
        yield* session.ready;
        return yield* session.client[WS_METHODS.serverRefreshUsageRates]({});
      }),
    ),
  );

  expect(Schema.decodeUnknownSync(UsagePricing)(pricing)).toEqual({
    status: "unavailable",
    source: "goat2:thread-snapshots",
    fetchedAt: null,
    knownModels: 0,
  });
  expect(host.sent).toEqual([]);
});

it("uses query_usage fast path directly without subscribing to cards or providers", async () => {
  const emptyAgg = {
    eventCount: 0,
    inputTokens: 0,
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    outputTokens: 0,
    reasoningTokens: 0,
    totalTokens: 0,
    cacheHitRate: 0,
    estimatedCostUsd: 0,
    effectiveCostUsd: 0,
    pricedEventCount: 0,
    unpricedEventCount: 0,
  };
  const codexAgg = {
    eventCount: 3,
    inputTokens: 1_200,
    cacheReadTokens: 400,
    cacheWriteTokens: 0,
    outputTokens: 500,
    reasoningTokens: 100,
    totalTokens: 2_100,
    cacheHitRate: 0.25,
    estimatedCostUsd: 0.42,
    effectiveCostUsd: 0.42,
    pricedEventCount: 3,
    unpricedEventCount: 0,
  };
  const snapshot: UsageLedgerSnapshot = {
    generatedAt: CHECKED_AT,
    today: {
      window: "today",
      totals: emptyAgg,
      byProvider: [],
      byModel: [],
      byDay: [],
      bySession: [],
    },
    week7d: {
      window: "week7d",
      totals: codexAgg,
      byProvider: [{ provider: "codex", aggregate: codexAgg }],
      byModel: [{ provider: "codex", model: "gpt-5.4", aggregate: codexAgg }],
      byDay: [{ day: "2026-12-01", provider: "codex", aggregate: codexAgg }],
      bySession: [
        {
          provider: "codex",
          sessionId: "sess-1",
          models: ["gpt-5.4"],
          firstSeen: "2026-12-01T09:00:00.000Z",
          lastSeen: "2026-12-01T10:00:00.000Z",
          aggregate: codexAgg,
        },
      ],
    },
    month30d: {
      window: "month30d",
      totals: codexAgg,
      byProvider: [{ provider: "codex", aggregate: codexAgg }],
      byModel: [{ provider: "codex", model: "gpt-5.4", aggregate: codexAgg }],
      byDay: [{ day: "2026-12-01", provider: "codex", aggregate: codexAgg }],
      bySession: [
        {
          provider: "codex",
          sessionId: "sess-1",
          models: ["gpt-5.4"],
          firstSeen: "2026-12-01T09:00:00.000Z",
          lastSeen: "2026-12-01T10:00:00.000Z",
          aggregate: codexAgg,
        },
      ],
    },
    all: {
      window: "all",
      totals: codexAgg,
      byProvider: [{ provider: "codex", aggregate: codexAgg }],
      byModel: [{ provider: "codex", model: "gpt-5.4", aggregate: codexAgg }],
      byDay: [{ day: "2026-12-01", provider: "codex", aggregate: codexAgg }],
      bySession: [
        {
          provider: "codex",
          sessionId: "sess-1",
          models: ["gpt-5.4"],
          firstSeen: "2026-12-01T09:00:00.000Z",
          lastSeen: "2026-12-01T10:00:00.000Z",
          aggregate: codexAgg,
        },
      ],
    },
  };

  const host = makeHostDouble({
    queryUsage: () => ({
      type: "command_result",
      ok: true,
      value: { usageLedger: snapshot },
    }),
  });

  const summary = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
          recordIdentity: false,
        });
        return yield* session.client[WS_METHODS.serverGetUsageSummary](DEFAULT_USAGE_INPUT);
      }),
    ),
  );

  const decoded = Schema.decodeUnknownSync(UsageSummary)(summary);
  expect(decoded.pricing.source).toBe("goat2:usage-ledger");
  expect(decoded.buckets).toHaveLength(1);
  expect(decoded.buckets[0]).toMatchObject({
    day: "2026-12-01",
    provider: "codex",
    model: "gpt-5.4",
    costUsd: 0.42,
    sessions: 1,
    totals: {
      uncachedInputTokens: 1_200,
      cachedInputTokens: 400,
      cacheCreationTokens: 0,
      outputTokens: 500,
      reasoningTokens: 100,
    },
  });
  expect(host.sent.some((frame) => frame.type === "query_usage")).toBe(true);
  expect(host.sent.some((frame) => frame.type === "subscribe_cards")).toBe(false);
  expect(host.sent.some((frame) => frame.type === "subscribe_providers")).toBe(false);
});

it("preserves full host totals when >50 sessions are truncated on the wire and never invents day splits", async () => {
  const emptyAgg = {
    eventCount: 0,
    inputTokens: 0,
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    outputTokens: 0,
    reasoningTokens: 0,
    totalTokens: 0,
    cacheHitRate: 0,
    estimatedCostUsd: 0,
    effectiveCostUsd: 0,
    pricedEventCount: 0,
    unpricedEventCount: 0,
  };
  const perSession = {
    eventCount: 1,
    inputTokens: 700,
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    outputTokens: 300,
    reasoningTokens: 0,
    totalTokens: 1_000,
    cacheHitRate: 0,
    estimatedCostUsd: 1,
    effectiveCostUsd: 1,
    pricedEventCount: 1,
    unpricedEventCount: 0,
  };
  const total75 = {
    eventCount: 75,
    inputTokens: 52_500,
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    outputTokens: 22_500,
    reasoningTokens: 0,
    totalTokens: 75_000,
    cacheHitRate: 0,
    estimatedCostUsd: 75,
    effectiveCostUsd: 75,
    pricedEventCount: 75,
    unpricedEventCount: 0,
  };
  const modelA = {
    ...total75,
    eventCount: 45,
    inputTokens: 31_500,
    outputTokens: 13_500,
    totalTokens: 45_000,
    estimatedCostUsd: 45,
    effectiveCostUsd: 45,
    pricedEventCount: 45,
  };
  const modelB = {
    ...total75,
    eventCount: 30,
    inputTokens: 21_000,
    outputTokens: 9_000,
    totalTokens: 30_000,
    estimatedCostUsd: 30,
    effectiveCostUsd: 30,
    pricedEventCount: 30,
  };
  const wire50Sessions = Array.from({ length: 50 }, (_, idx) => ({
    provider: "codex" as const,
    sessionId: `sess-${idx + 1}`,
    models: [idx < 30 ? "gpt-5.4" : "gpt-5.4-mini"],
    firstSeen: "2026-12-01T10:00:00.000Z",
    lastSeen: "2026-12-01T10:05:00.000Z",
    aggregate: perSession,
  }));
  const bucket75 = {
    window: "all" as const,
    totals: total75,
    byProvider: [{ provider: "codex" as const, aggregate: total75 }],
    byModel: [
      { provider: "codex" as const, model: "gpt-5.4", aggregate: modelA },
      { provider: "codex" as const, model: "gpt-5.4-mini", aggregate: modelB },
    ],
    byDay: [
      { day: "2026-11-30", provider: "codex" as const, aggregate: modelB },
      { day: "2026-12-01", provider: "codex" as const, aggregate: modelA },
    ],
    bySession: wire50Sessions,
  };
  const snapshot: UsageLedgerSnapshot = {
    generatedAt: CHECKED_AT,
    today: {
      window: "today",
      totals: emptyAgg,
      byProvider: [],
      byModel: [],
      byDay: [],
      bySession: [],
    },
    week7d: { ...bucket75, window: "week7d" },
    month30d: { ...bucket75, window: "month30d" },
    all: bucket75,
  };
  const subscriptionHost = makeHostDouble({
    subscriptions: { subscribe_usage: [{ type: "usage", snapshot }] },
  });
  const usageFrame = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(subscriptionHost.socket);
        yield* wire.hello;
        const frames = yield* Stream.runCollect(
          wire.subscribe({ type: "subscribe_usage" }).pipe(Stream.take(1)),
        );
        return Array.from(frames)[0];
      }),
    ),
  );
  if (usageFrame?.type !== "usage") throw new Error("expected usage snapshot frame");

  const host = makeHostDouble({
    queryUsage: () => ({ type: "command_result", ok: true, value: { usageLedger: snapshot } }),
  });
  const summary = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
          recordIdentity: false,
        });
        return yield* session.client[WS_METHODS.serverGetUsageSummary](DEFAULT_USAGE_INPUT);
      }),
    ),
  );
  const projected = buildUsageSummaryFromLedgerSnapshot({
    snapshot: usageFrame.snapshot,
    hostId: "machine",
    now: Date.parse(CHECKED_AT),
    timeZone: "UTC",
  });
  const merged = mergeUsage(
    [{ environmentId: EnvironmentId.make("machine"), label: "Machine", summary: projected }],
    USAGE_CONTRACT_VERSION,
  );
  expect(merged.totalTokens).toBe(75_000);
  expect(merged.costUsd).toBeCloseTo(75, 6);
  expect(merged.records).toBe(75);
  expect(merged.daily.map(({ day, totalTokens }) => ({ day, totalTokens }))).toEqual([
    { day: "2026-11-30", totalTokens: 30_000 },
    { day: "2026-12-01", totalTokens: 45_000 },
  ]);
  expect(merged.models.map(({ model, totalTokens }) => ({ model, totalTokens }))).toEqual([
    { model: "gpt-5.4", totalTokens: 45_000 },
    { model: "gpt-5.4-mini", totalTokens: 30_000 },
  ]);
  expect(summary.buckets.map(({ day, model }) => ({ day, model }))).toEqual([
    { day: "2026-11-30", model: "All models" },
    { day: "2026-12-01", model: "All models" },
  ]);
  expect(projected.buckets).toEqual(summary.buckets);
  const noDays = buildUsageSummaryFromLedgerSnapshot({
    snapshot: { ...snapshot, all: { ...bucket75, byDay: [] } },
    hostId: "machine",
    now: Date.parse(CHECKED_AT),
    timeZone: "UTC",
  });
  const noDaysMerged = mergeUsage(
    [{ environmentId: EnvironmentId.make("machine"), label: "Machine", summary: noDays }],
    USAGE_CONTRACT_VERSION,
  );
  expect(noDaysMerged.daily).toEqual([]);
  expect(noDaysMerged.totalTokens).toBe(75_000);
  expect(noDaysMerged.models.map(({ model }) => model)).toEqual(["gpt-5.4", "gpt-5.4-mini"]);
  expect(noDays.sources[0]?.status).toBe("partial");
});

it("falls back to cached query_usage on refresh timeout without switching to subscribe_cards", async () => {
  const emptyAgg = {
    eventCount: 0,
    inputTokens: 0,
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    outputTokens: 0,
    reasoningTokens: 0,
    totalTokens: 0,
    cacheHitRate: 0,
    estimatedCostUsd: 0,
    effectiveCostUsd: 0,
    pricedEventCount: 0,
    unpricedEventCount: 0,
  };
  const agg = {
    eventCount: 2,
    inputTokens: 600,
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    outputTokens: 400,
    reasoningTokens: 0,
    totalTokens: 1_000,
    cacheHitRate: 0,
    estimatedCostUsd: 0.5,
    effectiveCostUsd: 0.5,
    pricedEventCount: 2,
    unpricedEventCount: 0,
  };
  const cachedSnapshot: UsageLedgerSnapshot = {
    generatedAt: CHECKED_AT,
    today: {
      window: "today",
      totals: emptyAgg,
      byProvider: [],
      byModel: [],
      byDay: [],
      bySession: [],
    },
    week7d: {
      window: "week7d",
      totals: emptyAgg,
      byProvider: [],
      byModel: [],
      byDay: [],
      bySession: [],
    },
    month30d: {
      window: "month30d",
      totals: emptyAgg,
      byProvider: [],
      byModel: [],
      byDay: [],
      bySession: [],
    },
    all: {
      window: "all",
      totals: agg,
      byProvider: [{ provider: "codex", aggregate: agg }],
      byModel: [{ provider: "codex", model: "gpt-5.4", aggregate: agg }],
      byDay: [{ day: "2026-12-01", provider: "codex", aggregate: agg }],
      bySession: [],
    },
  };
  let refreshRequested!: () => void;
  const refreshSeen = new Promise<void>((resolve) => {
    refreshRequested = resolve;
  });
  const host = makeHostDouble({
    queryUsage: (frame) => {
      if (frame.refresh === true) {
        refreshRequested();
        // Simulate hung refresh scan (never replies).
        return undefined;
      }
      return { type: "command_result", ok: true, value: { usageLedger: cachedSnapshot } };
    },
  });

  const summary = await Effect.runPromise(
    Effect.gen(function* () {
      const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
        recordIdentity: false,
      });
      yield* session.ready;
      const fiber = yield* Effect.forkChild(
        session.client[WS_METHODS.serverGetUsageSummary]({
          ...DEFAULT_USAGE_INPUT,
          awaitRefresh: true,
        }),
      );
      yield* Effect.promise(() => refreshSeen);
      yield* TestClock.adjust("10 seconds");
      return yield* Fiber.join(fiber);
    }).pipe(Effect.scoped, Effect.provide(TestClock.layer())),
  );

  expect(summary.pricing.source).toBe("goat2:usage-ledger");
  expect(summary.sources[0]?.status).toBe("partial");
  expect(host.sent.some((frame) => frame.type === "subscribe_cards")).toBe(false);
  expect(host.sent.filter((frame) => frame.type === "query_usage")).toHaveLength(2);
});

it("never reports tokens outside the requested window for 24h, historical, or empty multi-model ranges and marks 24h partial", () => {
  const mkAgg = (tokens: number, events = 1) => ({
    eventCount: events,
    inputTokens: Math.floor(tokens * 0.7),
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    outputTokens: tokens - Math.floor(tokens * 0.7),
    reasoningTokens: 0,
    totalTokens: tokens,
    cacheHitRate: 0,
    estimatedCostUsd: tokens / 1_000,
    effectiveCostUsd: tokens / 1_000,
    pricedEventCount: events,
    unpricedEventCount: 0,
  });
  const emptyAgg = mkAgg(0, 0);
  const days = [
    "2026-11-26",
    "2026-11-27",
    "2026-11-28",
    "2026-11-29",
    "2026-11-30",
    "2026-12-01",
    "2026-12-02",
  ];
  const weekTotals = mkAgg(7_000, 7);
  const weekBucket = {
    window: "week7d" as const,
    totals: weekTotals,
    byProvider: [{ provider: "claude" as const, aggregate: weekTotals }],
    byModel: [
      { provider: "claude" as const, model: "claude-sonnet-4-6", aggregate: mkAgg(4_000, 4) },
      { provider: "claude" as const, model: "claude-opus-4-6", aggregate: mkAgg(3_000, 3) },
    ],
    byDay: days.map((day) => ({ day, provider: "claude" as const, aggregate: mkAgg(1_000, 1) })),
    // One multi-day session disables the bySession fast path.
    bySession: [
      {
        provider: "claude" as const,
        sessionId: "sess-multiday",
        models: ["claude-sonnet-4-6", "claude-opus-4-6"],
        firstSeen: "2026-11-26T10:00:00.000Z",
        lastSeen: "2026-12-02T10:00:00.000Z",
        aggregate: weekTotals,
      },
    ],
  };
  const snapshot: UsageLedgerSnapshot = {
    generatedAt: "2026-12-02T12:00:00.000Z",
    today: {
      window: "today",
      totals: emptyAgg,
      byProvider: [],
      byModel: [],
      byDay: [],
      bySession: [],
    },
    week7d: weekBucket,
    month30d: { ...weekBucket, window: "month30d" },
    all: { ...weekBucket, window: "all" },
  };
  const now = Date.parse("2026-12-02T12:00:00.000Z");

  // 1. Exact 7d window ending today: preserves the real byModel split with zero out-of-range leakage.
  const weekSummary = buildUsageSummaryFromLedgerSnapshot({
    snapshot,
    hostId: "machine",
    now,
    timeZone: "UTC",
    sinceDay: "2026-11-26",
    untilDay: "2026-12-02",
    resolution: "day",
  });
  const weekMerged = mergeUsage(
    [{ environmentId: EnvironmentId.make("machine"), label: "Machine", summary: weekSummary }],
    USAGE_CONTRACT_VERSION,
  );
  expect(weekMerged.totalTokens).toBe(7_000);
  expect(weekSummary.buckets.map((b) => b.day)).toEqual(days);
  expect(weekSummary.buckets.every((b) => b.model === "All models")).toBe(true);
  expect(weekMerged.models.map((b) => b.model).sort()).toEqual([
    "claude-opus-4-6",
    "claude-sonnet-4-6",
  ]);
  expect(weekSummary.sources[0]?.status).toBe("ok");

  // 2. Past 24 hours (12-01..12-02, resolution: "hour"): strictly <= 2,000 tokens (never 7,000),
  //    labelled "All models", and marked partial because hourly buckets are unavailable.
  const hourSummary = buildUsageSummaryFromLedgerSnapshot({
    snapshot,
    hostId: "machine",
    now,
    timeZone: "UTC",
    sinceDay: "2026-12-01",
    untilDay: "2026-12-02",
    resolution: "hour",
  });
  const hourMerged = mergeUsage(
    [{ environmentId: EnvironmentId.make("machine"), label: "Machine", summary: hourSummary }],
    USAGE_CONTRACT_VERSION,
  );
  expect(hourMerged.totalTokens).toBe(2_000);
  expect(hourSummary.buckets.map((b) => b.day)).toEqual(["2026-12-01", "2026-12-02"]);
  expect(hourSummary.buckets.every((b) => b.model === "All models")).toBe(true);
  expect(hourSummary.sources[0]?.status).toBe("partial");
  expect(hourSummary.sources[0]?.message).toContain("Hourly breakdown");

  // 3. Historical range (11-27..11-28): strictly 2,000 tokens dated 11-27 and 11-28.
  const histSummary = buildUsageSummaryFromLedgerSnapshot({
    snapshot,
    hostId: "machine",
    now,
    timeZone: "UTC",
    sinceDay: "2026-11-27",
    untilDay: "2026-11-28",
    resolution: "day",
  });
  const histMerged = mergeUsage(
    [{ environmentId: EnvironmentId.make("machine"), label: "Machine", summary: histSummary }],
    USAGE_CONTRACT_VERSION,
  );
  expect(histMerged.totalTokens).toBe(2_000);
  expect(histSummary.buckets.map((b) => b.day)).toEqual(["2026-11-27", "2026-11-28"]);

  // 4. Empty range (October): 0 buckets and 0 tokens (never 7,000 dated today).
  const emptySummary = buildUsageSummaryFromLedgerSnapshot({
    snapshot,
    hostId: "machine",
    now,
    timeZone: "UTC",
    sinceDay: "2026-10-01",
    untilDay: "2026-10-05",
    resolution: "day",
  });
  const emptyMerged = mergeUsage(
    [{ environmentId: EnvironmentId.make("machine"), label: "Machine", summary: emptySummary }],
    USAGE_CONTRACT_VERSION,
  );
  expect(emptySummary.buckets).toHaveLength(0);
  expect(emptyMerged.totalTokens).toBe(0);
  expect(emptySummary.sinceDay).toBe("2026-10-01");
  expect(emptySummary.untilDay).toBe("2026-10-05");
});

it("falls back to thread snapshots when an older host rejects query_usage with phone.rs not_authorized error frame", async () => {
  const entries: ServerProviderEntry[] = [makeProviderEntry("codex-primary", "codex")];
  const cardLegacy = makeCard(
    "thread-legacy",
    "codex-primary",
    "gpt-5.4",
    {
      usedTokens: 2_500,
      totalProcessedTokens: 2_500,
      inputTokens: 1_500,
      outputTokens: 1_000,
    },
    { cardSeq: 1, updatedAt: CHECKED_AT },
  );
  const host = makeHostDouble({
    onSend(frame, { push }) {
      if (frame.type === "subscribe_providers") {
        push({ type: "providers", subId: frame.subId, providers: entries });
      } else if (frame.type === "subscribe_cards") {
        push({ type: "card_changed", subId: frame.subId, card: cardLegacy });
        push({
          type: "cards_caught_up",
          subId: frame.subId,
          cursor: { epoch: "epoch-1", cardSeq: 1 },
        });
      }
    },
    queryUsage: (frame) => ({
      type: "error",
      reqId: frame.reqId,
      code: "not_authorized",
      message: "this frame is not allowed on a phone connection",
    }),
  });

  const summary = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
          recordIdentity: false,
        });
        return yield* session.client[WS_METHODS.serverGetUsageSummary](DEFAULT_USAGE_INPUT);
      }),
    ),
  );

  expect(summary.pricing.source).toBe("goat2:thread-snapshots");
  expect(summary.buckets).toHaveLength(1);
  expect(summary.buckets[0]?.totals.uncachedInputTokens).toBe(1_500);
  expect(host.sent.some((frame) => frame.type === "subscribe_cards")).toBe(true);
});

it("honors omitProviders: true by skipping subscribe_providers on fallback summary and provider refresh", async () => {
  const card = makeCard(
    "thr_omit",
    "codex",
    "gpt-5.4",
    { usedTokens: 500, totalProcessedTokens: 500, inputTokens: 300, outputTokens: 200 },
    { cardSeq: 1 },
  );
  const host = makeHostDouble({
    onSend(frame, { push }) {
      if (frame.type === "subscribe_cards") {
        push({ type: "card_changed", subId: frame.subId, card });
        push({
          type: "cards_caught_up",
          subId: frame.subId,
          cursor: { epoch: "epoch-1", cardSeq: 1 },
        });
      }
    },
  });

  const summary = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: false,
        });
        const usage = yield* (
          session.client[WS_METHODS.serverGetUsageSummary] as (
            input: Record<string, unknown>,
          ) => Effect.Effect<UsageSummary, UsageReadError>
        )({
          ...DEFAULT_USAGE_INPUT,
          omitProviders: true,
        });
        yield* session.client[WS_METHODS.serverRefreshProviders]({
          omitProviders: true,
        });
        return usage;
      }),
    ),
  );

  expect(summary.buckets).toHaveLength(1);
  expect(host.sent.some((frame) => frame.type === "subscribe_providers")).toBe(false);
  expect(host.sent.some((frame) => frame.type === "refresh_providers")).toBe(true);
});

it("selects quarter90d and applies modelFilter on buildUsageSummaryFromLedgerSnapshot", () => {
  const mkAgg = (tokens: number, events = 1) => ({
    eventCount: events,
    inputTokens: Math.floor(tokens * 0.7),
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    outputTokens: tokens - Math.floor(tokens * 0.7),
    reasoningTokens: 0,
    totalTokens: tokens,
    cacheHitRate: 0,
    estimatedCostUsd: tokens / 1_000,
    effectiveCostUsd: tokens / 1_000,
    pricedEventCount: events,
    unpricedEventCount: 0,
  });
  const emptyAgg = mkAgg(0, 0);
  const q90Bucket = {
    window: "quarter90d" as const,
    totals: mkAgg(5_000, 5),
    byProvider: [{ provider: "claude" as const, aggregate: mkAgg(5_000, 5) }],
    byModel: [
      { provider: "claude" as const, model: "claude-opus-4-6", aggregate: mkAgg(3_000, 3) },
      { provider: "claude" as const, model: "claude-sonnet-4-6", aggregate: mkAgg(2_000, 2) },
    ],
    byDay: [
      { day: "2026-09-10", provider: "claude" as const, aggregate: mkAgg(2_000, 2) },
      { day: "2026-12-01", provider: "claude" as const, aggregate: mkAgg(3_000, 3) },
    ],
    bySession: [],
  };
  const snapshot: UsageLedgerSnapshot = {
    generatedAt: "2026-12-01T12:00:00.000Z",
    today: {
      window: "today",
      totals: emptyAgg,
      byProvider: [],
      byModel: [],
      byDay: [],
      bySession: [],
    },
    week7d: {
      window: "week7d",
      totals: emptyAgg,
      byProvider: [],
      byModel: [],
      byDay: [],
      bySession: [],
    },
    month30d: {
      window: "month30d",
      totals: emptyAgg,
      byProvider: [],
      byModel: [],
      byDay: [],
      bySession: [],
    },
    quarter90d: q90Bucket,
    all: { ...q90Bucket, window: "all" },
  };
  const now = Date.parse("2026-12-01T12:00:00.000Z");

  const filtered = buildUsageSummaryFromLedgerSnapshot({
    snapshot,
    hostId: "machine",
    now,
    timeZone: "UTC",
    sinceDay: "2026-09-03",
    untilDay: "2026-12-01",
    resolution: "day",
    modelFilter: {
      include: [{ provider: "claude", model: "claude-opus-4-6" }],
    },
  });

  expect(filtered.buckets).toHaveLength(0);
  expect(filtered.periodModels).toHaveLength(1);
  expect(filtered.periodModels?.[0]?.model).toBe("claude-opus-4-6");
  expect(filtered.periodModels?.[0]?.totals.uncachedInputTokens).toBe(2_100);
  const merged = mergeUsage(
    [{ environmentId: EnvironmentId.make("machine"), label: "Machine", summary: filtered }],
    USAGE_CONTRACT_VERSION,
  );
  expect(merged.totalTokens).toBe(3_000);
  expect(merged.daily).toEqual([]);
  expect(merged.models.map(({ model, totalTokens }) => ({ model, totalTokens }))).toEqual([
    { model: "claude-opus-4-6", totalTokens: 3_000 },
  ]);
  expect(filtered.sources[0]?.status).toBe("partial");
  expect(filtered.modelFilter).toEqual({
    include: [{ provider: "claude", model: "claude-opus-4-6" }],
  });
});
