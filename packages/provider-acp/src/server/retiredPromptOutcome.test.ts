import { assert, describe, it } from "@effect/vitest";
import {
  ProviderTurnId,
  type OrchestrationV2ProviderTurn,
  type ProviderDriverKind,
} from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as TestClock from "effect/testing/TestClock";
import type { ActiveAcpTurn, PendingRuntimeRequest } from "./activeTurn.ts";
import type { AcpAdapterV2Flavor } from "./adapterFlavor.ts";
import {
  makeAcpOpenAgentRequests,
  makeHeldPromptIdleReplyScheduler,
  makePromptInactivityPaused,
  trackIncomingAcpAgentRequest,
  type PromptOutcomeCheck,
} from "./retiredPromptOutcome.ts";

const DRIVER: ProviderDriverKind = "antigravity";

const makeActiveTurn = Effect.fn("retiredPromptOutcomeTest.makeActiveTurn")(function* (
  outcomeCheck: PromptOutcomeCheck,
) {
  const startedAt = yield* DateTime.now;
  const promptDispatched = yield* Deferred.make<void>();
  yield* Deferred.succeed(promptDispatched, undefined);
  const context: ActiveAcpTurn = {
    input: {} as ActiveAcpTurn["input"],
    providerTurnId: ProviderTurnId.make(
      "provider-turn:test:1",
    ) as OrchestrationV2ProviderTurn["id"],
    nativeThreadId: "native-session-1",
    nativeTurnId: "native-turn-1",
    startedAt,
    completed: yield* Deferred.make<void>(),
    itemOrdinals: new Map(),
    user: { current: null, nextSegment: 0, closedNamedSegments: new Map() },
    assistant: { current: null, nextSegment: 0, closedNamedSegments: new Map() },
    closingAssistantSegments: [],
    reasoning: { current: null, nextSegment: 0, closedNamedSegments: new Map() },
    contextUsage: null,
    nativeMetadata: null,
    tools: new Map(),
    toolUpdatesSkipped: new Map(),
    toolStartedAt: new Map(),
    subagents: new Map(),
    subagentsBySessionId: new Map(),
    pendingSubagentNotifications: new Map(),
    toolCallIdsByBackgroundTaskId: new Map(),
    backgroundCommands: new Map(),
    persistentBackgroundTaskIds: new Set(),
    awaitingBackgroundHydration: new Set(),
    pendingInjectedReport: new Set(),
    earlyInjectedReportObserved: false,
    plans: new Map(),
    interrupted: false,
    finalized: false,
    finalizedStatus: null,
    promptSettled: false,
    promptSettledStatus: null,
    workAccepted: false,
    promptWireSettled: yield* Deferred.make<void>(),
    promptSequence: 1,
    outcomeResumed: false,
    promptUsage: undefined,
    backgroundFinalizeGeneration: 0,
    heldPromptIdleGeneration: 0,
    replyOpen: false,
    lastProgressAt: 0,
    inactivityWatchdog: undefined,
    inactivityOutcomeCheck: outcomeCheck,
    turnOutcomeCheck: outcomeCheck,
    promptDispatched,
    foregroundIdle: yield* Deferred.make<void>(),
  };
  return context;
});

describe("makeHeldPromptIdleReplyScheduler", () => {
  it.effect("retries on 3s/10s/30s backoff and settles when a later check sees completed", () =>
    Effect.gen(function* () {
      let checks = 0;
      let finalized = 0;
      const scope = yield* Effect.scope;
      const context = yield* makeActiveTurn((_result, options) => {
        assert.equal(options?.idleReply, true);
        checks += 1;
        return checks < 3 ? Effect.undefined : Effect.succeed("completed" as const);
      });
      const activeTurn = yield* Ref.make<ActiveAcpTurn | null>(context);
      const schedule = makeHeldPromptIdleReplyScheduler({
        driver: DRIVER,
        flavor: {},
        enabled: () => true,
        activeTurn,
        isHeldPromptIdleBlocked: () => Effect.succeed(false),
        runAtGeneration: (_gen, effect) => effect.pipe(Effect.map(Option.some)),
        currentGeneration: Effect.succeed(1),
        finalizeTurn: (turn, status) =>
          Effect.sync(() => {
            assert.equal(status, "completed");
            turn.finalized = true;
            finalized += 1;
          }),
        sessionScope: scope,
      });

      yield* schedule(context);
      yield* TestClock.adjust("2999 millis");
      assert.equal(checks, 0);
      assert.equal(finalized, 0);

      // Attempt 1 at 3 s returns undefined -> schedules +10 s retry.
      yield* TestClock.adjust("1 millis");
      assert.equal(checks, 1);
      assert.equal(finalized, 0);
      assert.isFalse(yield* Deferred.isDone(context.foregroundIdle));

      // Attempt 2 at +10 s returns undefined -> schedules +30 s retry.
      yield* TestClock.adjust("9999 millis");
      assert.equal(checks, 1);
      yield* TestClock.adjust("1 millis");
      assert.equal(checks, 2);
      assert.equal(finalized, 0);
      assert.isFalse(yield* Deferred.isDone(context.foregroundIdle));

      // Attempt 3 at +30 s returns "completed" -> releases foregroundIdle and finalizes.
      yield* TestClock.adjust("29999 millis");
      assert.equal(checks, 2);
      yield* TestClock.adjust("1 millis");
      assert.equal(checks, 3);
      assert.equal(finalized, 1);
      assert.isTrue(context.promptSettled);
      assert.isTrue(yield* Deferred.isDone(context.foregroundIdle));

      // No further retries after settlement.
      yield* TestClock.adjust("120 seconds");
      assert.equal(checks, 3);
      assert.equal(finalized, 1);
    }).pipe(Effect.scoped),
  );

  it.effect("stops after the three bounded backoff attempts when outcome stays incomplete", () =>
    Effect.gen(function* () {
      let checks = 0;
      let finalized = 0;
      const scope = yield* Effect.scope;
      const context = yield* makeActiveTurn(() => {
        checks += 1;
        return Effect.undefined;
      });
      const activeTurn = yield* Ref.make<ActiveAcpTurn | null>(context);
      const schedule = makeHeldPromptIdleReplyScheduler({
        driver: DRIVER,
        flavor: {},
        enabled: () => true,
        activeTurn,
        isHeldPromptIdleBlocked: () => Effect.succeed(false),
        runAtGeneration: (_gen, effect) => effect.pipe(Effect.map(Option.some)),
        currentGeneration: Effect.succeed(1),
        finalizeTurn: () =>
          Effect.sync(() => {
            finalized += 1;
          }),
        sessionScope: scope,
      });

      yield* schedule(context);
      yield* TestClock.adjust("3 seconds");
      assert.equal(checks, 1);
      yield* TestClock.adjust("10 seconds");
      assert.equal(checks, 2);
      yield* TestClock.adjust("30 seconds");
      assert.equal(checks, 3);
      yield* TestClock.adjust("120 seconds");
      assert.equal(checks, 3);
      assert.equal(finalized, 0);
      assert.isFalse(yield* Deferred.isDone(context.foregroundIdle));
    }).pipe(Effect.scoped),
  );

  it.effect("stops without settling when hasPendingReply reports an unread inbox wake", () =>
    Effect.gen(function* () {
      let pendingReplyCalls = 0;
      let outcomeChecks = 0;
      let finalized = 0;
      const scope = yield* Effect.scope;
      const context = yield* makeActiveTurn(() => {
        outcomeChecks += 1;
        return Effect.succeed("completed" as const);
      });
      const activeTurn = yield* Ref.make<ActiveAcpTurn | null>(context);
      const flavor: AcpAdapterV2Flavor = {
        hasPendingReply: () =>
          Effect.sync(() => {
            pendingReplyCalls += 1;
            return true;
          }),
      };
      const schedule = makeHeldPromptIdleReplyScheduler({
        driver: DRIVER,
        flavor,
        enabled: () => true,
        activeTurn,
        isHeldPromptIdleBlocked: () => Effect.succeed(false),
        runAtGeneration: (_gen, effect) => effect.pipe(Effect.map(Option.some)),
        currentGeneration: Effect.succeed(1),
        finalizeTurn: () =>
          Effect.sync(() => {
            finalized += 1;
          }),
        sessionScope: scope,
      });

      yield* schedule(context);
      yield* TestClock.adjust("3 seconds");
      assert.equal(pendingReplyCalls, 1);
      assert.equal(outcomeChecks, 0);
      assert.equal(finalized, 0);
      assert.isFalse(yield* Deferred.isDone(context.foregroundIdle));

      yield* TestClock.adjust("60 seconds");
      assert.equal(pendingReplyCalls, 1);
      assert.equal(outcomeChecks, 0);
      assert.equal(finalized, 0);
    }).pipe(Effect.scoped),
  );

  it.effect("aborts settlement when heldPromptIdleGeneration bumps mid-wait or mid-check", () =>
    Effect.gen(function* () {
      let checks = 0;
      let finalized = 0;
      const checkStarted = yield* Deferred.make<void>();
      const releaseCheck = yield* Deferred.make<void>();
      const scope = yield* Effect.scope;
      const context = yield* makeActiveTurn(() =>
        Effect.gen(function* () {
          checks += 1;
          yield* Deferred.succeed(checkStarted, undefined);
          yield* Deferred.await(releaseCheck);
          return "completed" as const;
        }),
      );
      const activeTurn = yield* Ref.make<ActiveAcpTurn | null>(context);
      const schedule = makeHeldPromptIdleReplyScheduler({
        driver: DRIVER,
        flavor: {},
        enabled: () => true,
        activeTurn,
        isHeldPromptIdleBlocked: () => Effect.succeed(false),
        runAtGeneration: (_gen, effect) => effect.pipe(Effect.map(Option.some)),
        currentGeneration: Effect.succeed(1),
        finalizeTurn: () =>
          Effect.sync(() => {
            finalized += 1;
          }),
        sessionScope: scope,
      });

      // Part A: steer bumps heldPromptIdleGeneration during the quiet window.
      yield* schedule(context);
      yield* TestClock.adjust("1 second");
      context.heldPromptIdleGeneration += 1;
      yield* TestClock.adjust("60 seconds");
      assert.equal(checks, 0);
      assert.equal(finalized, 0);

      // Part B: steer bumps heldPromptIdleGeneration while outcomeCheck is in flight.
      yield* schedule(context);
      yield* TestClock.adjust("3 seconds");
      yield* Deferred.await(checkStarted);
      assert.equal(checks, 1);
      context.heldPromptIdleGeneration += 1;
      yield* Deferred.succeed(releaseCheck, undefined);
      yield* TestClock.adjust("60 seconds");
      assert.equal(finalized, 0);
      assert.isFalse(yield* Deferred.isDone(context.foregroundIdle));
    }).pipe(Effect.scoped),
  );

  it.effect("aborts settlement when the prompt answers on the wire while check is in flight", () =>
    Effect.gen(function* () {
      let finalized = 0;
      const checkStarted = yield* Deferred.make<void>();
      const releaseCheck = yield* Deferred.make<void>();
      const scope = yield* Effect.scope;
      const context = yield* makeActiveTurn(() =>
        Effect.gen(function* () {
          yield* Deferred.succeed(checkStarted, undefined);
          yield* Deferred.await(releaseCheck);
          return "completed" as const;
        }),
      );
      const activeTurn = yield* Ref.make<ActiveAcpTurn | null>(context);
      const schedule = makeHeldPromptIdleReplyScheduler({
        driver: DRIVER,
        flavor: {},
        enabled: () => true,
        activeTurn,
        isHeldPromptIdleBlocked: () => Effect.succeed(false),
        runAtGeneration: (_gen, effect) => effect.pipe(Effect.map(Option.some)),
        currentGeneration: Effect.succeed(1),
        finalizeTurn: () =>
          Effect.sync(() => {
            finalized += 1;
          }),
        sessionScope: scope,
      });

      yield* schedule(context);
      yield* TestClock.adjust("3 seconds");
      yield* Deferred.await(checkStarted);
      yield* Deferred.succeed(context.promptWireSettled, undefined);
      yield* Deferred.succeed(releaseCheck, undefined);
      yield* TestClock.adjust("60 seconds");
      assert.equal(finalized, 0);
      assert.isFalse(yield* Deferred.isDone(context.foregroundIdle));
    }).pipe(Effect.scoped),
  );

  it.effect(
    "pauses inactivity on foreground tools and incoming requests but not detached tools",
    () =>
      Effect.gen(function* () {
        const openAgentRequests = makeAcpOpenAgentRequests();
        const pendingRuntimeRequests = yield* Ref.make(new Map<string, PendingRuntimeRequest>());
        const context = yield* makeActiveTurn(() => Effect.undefined);
        const activeTurn = yield* Ref.make<ActiveAcpTurn | null>(context);
        const paused = makePromptInactivityPaused({
          flavor: {
            isDetachedBackgroundTool: (tool) => tool.title === "Run schedule",
          },
          getOpenAgentRequests: () => openAgentRequests,
          pendingRuntimeRequests,
          hasDeferredBackgroundWork: () => false,
        });

        // Detached schedule tool does not pause inactivity.
        context.tools.set("call_schedule", {
          toolCallId: "call_schedule",
          title: "Run schedule",
          kind: "other",
          status: "in_progress",
        });
        assert.isFalse(yield* paused(context));

        // Non-detached foreground command pauses inactivity.
        context.tools.set("call_cmd", {
          toolCallId: "call_cmd",
          title: "npm test",
          kind: "execute",
          status: "in_progress",
        });
        assert.isTrue(yield* paused(context));

        // Completing foreground command unpauses; incoming agent request pauses and bumps generation.
        context.tools.delete("call_cmd");
        assert.isFalse(yield* paused(context));
        const beforeGen = context.heldPromptIdleGeneration;
        yield* trackIncomingAcpAgentRequest(openAgentRequests, activeTurn, "req-1");
        assert.equal(context.heldPromptIdleGeneration, beforeGen + 1);
        assert.isTrue(yield* paused(context));
      }),
  );
});
