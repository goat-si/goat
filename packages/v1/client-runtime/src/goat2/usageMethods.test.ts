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
} from "@goat/contracts";
import { mergeUsage } from "@goat/shared/usageMerge";
import type {
  ProviderCapabilities,
  ServerProviderEntry,
  ThreadCard,
  ThreadTokenUsageSnapshot,
} from "@goat2/contracts-rs";
import { aggregateThreadTokenUsage } from "@goat2/usage-model";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Schema from "effect/Schema";
import * as TestClock from "effect/testing/TestClock";
import { Goat2PenConnectionTarget, type PreparedConnection } from "../connection/model.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";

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
