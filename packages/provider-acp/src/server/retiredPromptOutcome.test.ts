import { assert, describe, it } from "@effect/vitest";
import {
  ProviderDriverKind,
  ProviderTurnId,
  type OrchestrationV2ProviderTurn,
} from "@goat/contracts";
import * as EffectAcpErrors from "effect-acp/errors";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Ref from "effect/Ref";
import * as Semaphore from "effect/Semaphore";
import * as TestClock from "effect/testing/TestClock";
import type { ActiveAcpTurn, PendingRuntimeRequest } from "./activeTurn.ts";
import {
  makeAcpOpenAgentRequests,
  makeAcpStopEscalation,
  makeHeldPromptIdleReplyScheduler,
  makePromptInactivityPaused,
  trackIncomingAcpAgentRequest,
  type PromptOutcomeCheck,
} from "./retiredPromptOutcome.ts";

const DRIVER = ProviderDriverKind.make("antigravity");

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
        runAtGeneration: (_gen, effect) => effect.pipe(Effect.asSome),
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
        runAtGeneration: (_gen, effect) => effect.pipe(Effect.asSome),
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
      const flavor = {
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
        runAtGeneration: (_gen, effect) => effect.pipe(Effect.asSome),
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
        runAtGeneration: (_gen, effect) => effect.pipe(Effect.asSome),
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
        runAtGeneration: (_gen, effect) => effect.pipe(Effect.asSome),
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
          status: "inProgress",
          data: {},
        });
        assert.isFalse(yield* paused(context));

        // Non-detached foreground command pauses inactivity.
        context.tools.set("call_cmd", {
          toolCallId: "call_cmd",
          title: "npm test",
          kind: "execute",
          status: "inProgress",
          data: {},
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

describe("makeAcpStopEscalation", () => {
  const makeHarness = Effect.fn("retiredPromptOutcomeTest.makeStopHarness")(function* () {
    const runtimeCallbackPermit = yield* Semaphore.make(1);
    const runtimeCallbackGeneration = yield* Ref.make(1);
    const openAgentRequests = makeAcpOpenAgentRequests();
    openAgentRequests.ids.add("req-in-flight");
    let quarantinedGen: number | null = null;
    let finalizedCount = 0;
    let terminatedGroup = 0;
    let closedScope = 0;
    let restartMarked = 0;
    let rootStopResolved = 0;
    const context = yield* makeActiveTurn(() => Effect.undefined);
    const escalation = makeAcpStopEscalation({
      runtimeCallbackPermit,
      runtimeCallbackGeneration,
      getOpenAgentRequests: () => openAgentRequests,
      quarantineNativeTransportAtGeneration: (gen) =>
        Effect.sync(() => {
          quarantinedGen = gen;
        }),
      advanceRuntimeCallbackGeneration: Ref.updateAndGet(runtimeCallbackGeneration, (g) => g + 1),
      finalizeTurn: (turn, status) =>
        Effect.gen(function* () {
          assert.equal(status, "interrupted");
          turn.finalized = true;
          finalizedCount += 1;
          yield* Deferred.succeed(turn.completed, undefined);
        }),
      getTerminateProcessGroup: () =>
        Effect.sync(() => {
          terminatedGroup += 1;
        }),
      closeRuntimeScope: Effect.sync(() => {
        closedScope += 1;
      }),
      markRestartRequired: Effect.sync(() => {
        restartMarked += 1;
      }),
    });
    return {
      context,
      escalation,
      openAgentRequests,
      runtimeCallbackGeneration,
      onRootStopResolved: Effect.sync(() => {
        rootStopResolved += 1;
      }),
      state: () => ({
        quarantinedGen,
        finalizedCount,
        terminatedGroup,
        closedScope,
        restartMarked,
        rootStopResolved,
      }),
    };
  });

  it.effect("immediately escalates teardown and finalizes interrupted when cancel fails", () =>
    Effect.gen(function* () {
      const h = yield* makeHarness();
      yield* h.escalation.runEscalatingStop({
        context: h.context,
        cancel: Effect.fail(
          new EffectAcpErrors.AcpTransportError({
            detail: "runtime already retired",
            cause: undefined,
          }),
        ),
        restartRuntimeAfterInterrupt: true,
        onRootStopResolved: h.onRootStopResolved,
      });
      assert.deepEqual(h.state(), {
        quarantinedGen: 1,
        finalizedCount: 1,
        terminatedGroup: 1,
        closedScope: 1,
        restartMarked: 1,
        rootStopResolved: 1,
      });
      assert.equal(h.openAgentRequests.ids.size, 0);
      assert.equal(yield* Ref.get(h.runtimeCallbackGeneration), 2);
      assert.isTrue(h.context.finalized);
    }),
  );

  it.effect(
    "escalates after 500ms settle grace when cancel succeeds but turn does not finalize",
    () =>
      Effect.gen(function* () {
        const h = yield* makeHarness();
        const fiber = yield* h.escalation
          .runEscalatingStop({
            context: h.context,
            cancel: Effect.void,
            restartRuntimeAfterInterrupt: true,
            onRootStopResolved: h.onRootStopResolved,
          })
          .pipe(Effect.forkScoped);

        yield* TestClock.adjust("499 millis");
        assert.equal(h.state().finalizedCount, 0);
        yield* TestClock.adjust("1 millis");
        yield* Fiber.join(fiber);
        assert.deepEqual(h.state(), {
          quarantinedGen: 1,
          finalizedCount: 1,
          terminatedGroup: 1,
          closedScope: 1,
          restartMarked: 1,
          rootStopResolved: 1,
        });
      }).pipe(Effect.scoped),
  );

  it.effect(
    "skips teardown escalation when cancel finalizes the turn cleanly within settle grace",
    () =>
      Effect.gen(function* () {
        const h = yield* makeHarness();
        yield* h.escalation.runEscalatingStop({
          context: h.context,
          cancel: Effect.gen(function* () {
            h.context.finalized = true;
            yield* Deferred.succeed(h.context.completed, undefined);
          }),
          restartRuntimeAfterInterrupt: true,
          onRootStopResolved: h.onRootStopResolved,
        });
        assert.deepEqual(h.state(), {
          quarantinedGen: null,
          finalizedCount: 0,
          terminatedGroup: 0,
          closedScope: 0,
          restartMarked: 1,
          rootStopResolved: 1,
        });
      }),
  );

  it.effect("contains orphan runtime on Stop when no active turn remains", () =>
    Effect.gen(function* () {
      const h = yield* makeHarness();
      const order: Array<string> = [];
      yield* h.escalation.runOrphanEscalatingStop({
        quarantineStoppedRun: Effect.sync(() => {
          order.push("quarantine");
        }),
        cancelPendingRuntimeRequests: Effect.sync(() => {
          order.push("cancelRequests");
        }),
        terminalizeCarryoverSubagents: Effect.sync(() => {
          order.push("terminalizeCarryover");
        }),
        cancel: Effect.fail(
          new EffectAcpErrors.AcpTransportError({
            detail: "already stopped",
            cause: undefined,
          }),
        ),
        onRootStopResolved: h.onRootStopResolved,
      });
      assert.deepEqual(order, ["quarantine", "cancelRequests", "terminalizeCarryover"]);
      assert.deepEqual(h.state(), {
        quarantinedGen: 1,
        finalizedCount: 0,
        terminatedGroup: 1,
        closedScope: 1,
        restartMarked: 1,
        rootStopResolved: 1,
      });
    }),
  );
});
