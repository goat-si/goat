import * as McpAppModelContext from "../mcpApps/McpAppModelContext.ts";
import { assert, it } from "@effect/vitest";
import {
  DEFAULT_SERVER_SETTINGS,
  EventId,
  type OrchestrationV2StoredEvent,
  MessageId,
  type ModelSelection,
  NodeId,
  type OrchestrationV2ConversationMessage,
  type OrchestrationV2Run,
  type OrchestrationV2ProviderThread,
  type OrchestrationV2ThreadProjection,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  ProviderSessionId,
  ProviderThreadId,
  ProviderTurnId,
  RunAttemptId,
  RunId,
  ThreadId,
} from "@goat/contracts";
import * as Deferred from "effect/Deferred";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import * as TestClock from "effect/testing/TestClock";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";

import { CodexProviderCapabilitiesV2 } from "./Adapters/CodexAdapterV2.ts";
import * as ProjectionStore from "./ProjectionStore.ts";
import * as EventSink from "./EventSink.ts";
import type * as ProviderAdapter from "@goat/provider-core/server/ProviderAdapter";
import * as ProviderSessionManager from "./ProviderSessionManager.ts";
import * as ProviderTurnControlService from "./ProviderTurnControlService.ts";
import * as ServerSettings from "../serverSettings.ts";

const driver = ProviderDriverKind.make("codex");
const providerInstanceId = ProviderInstanceId.make("codex");
const modelSelection = {
  instanceId: providerInstanceId,
  model: "gpt-5.4",
} satisfies ModelSelection;

function makeProjection(input: {
  readonly now: DateTime.Utc;
  readonly threadId: ThreadId;
  readonly providerThread: OrchestrationV2ProviderThread;
  readonly providerTurnId: ProviderTurnId;
  readonly attemptId: RunAttemptId;
}): OrchestrationV2ThreadProjection {
  const runId = RunId.make("run:restart-session");
  const nodeId = NodeId.make("node:restart-session");
  return {
    thread: {
      createdBy: "user",
      creationSource: "web",
      id: input.threadId,
      projectId: ProjectId.make("project:restart-session"),
      title: "Restart session",
      providerInstanceId,
      modelSelection,
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      worktreePath: "/workspace",
      activeProviderThreadId: input.providerThread.id,
      lineage: {
        parentThreadId: null,
        relationshipToParent: null,
        rootThreadId: input.threadId,
      },
      forkedFrom: null,
      createdAt: input.now,
      updatedAt: input.now,
      archivedAt: null,
      settledOverride: null,
      settledAt: null,
      lastVisitedAt: null,
      deletedAt: null,
    },
    runs: [],
    attempts: [
      {
        id: input.attemptId,
        runId,
        attemptOrdinal: 1,
        rootNodeId: nodeId,
        providerInstanceId,
        providerThreadId: input.providerThread.id,
        providerTurnId: input.providerTurnId,
        reason: "initial",
        status: "superseded",
        startedAt: input.now,
        completedAt: input.now,
      },
    ],
    nodes: [],
    subagents: [],
    providerSessions: [],
    providerThreads: [input.providerThread],
    providerTurns: [
      {
        id: input.providerTurnId,
        providerThreadId: input.providerThread.id,
        nodeId,
        runAttemptId: input.attemptId,
        nativeTurnRef: {
          driver,
          nativeId: "native-turn:restart-session",
          strength: "strong",
        },
        ordinal: 1,
        status: "running",
        startedAt: input.now,
        completedAt: null,
      },
    ],
    runtimeRequests: [],
    messages: [],
    plans: [],
    turnItems: [],
    checkpointScopes: [],
    checkpoints: [],
    contextHandoffs: [],
    contextTransfers: [],
    visibleTurnItems: [],
    updatedAt: input.now,
  };
}

it.effect(
  "interrupts the historical session only for the exact committed restart replacement",
  () =>
    Effect.gen(function* () {
      const now = yield* DateTime.now;
      const threadId = ThreadId.make("thread:restart-session");
      const oldSessionId = ProviderSessionId.make("provider-session:restart-session:old");
      const replacementSessionId = ProviderSessionId.make(
        "provider-session:restart-session:replacement",
      );
      const unrelatedSessionId = ProviderSessionId.make(
        "provider-session:restart-session:unrelated",
      );
      const providerThreadId = ProviderThreadId.make("provider-thread:restart-session");
      const providerTurnId = ProviderTurnId.make("provider-turn:restart-session");
      const attemptId = RunAttemptId.make("run-attempt:restart-session");
      const providerThread: OrchestrationV2ProviderThread = {
        id: providerThreadId,
        driver,
        providerInstanceId,
        providerSessionId: replacementSessionId,
        appThreadId: threadId,
        ownerNodeId: null,
        nativeThreadRef: {
          driver,
          nativeId: "native-thread:restart-session",
          strength: "strong",
        },
        nativeConversationHeadRef: null,
        status: "not_loaded",
        firstRunOrdinal: 1,
        lastRunOrdinal: 1,
        handoffIds: [],
        forkedFrom: null,
        createdAt: now,
        updatedAt: now,
      };
      const projection = yield* Ref.make(
        makeProjection({ now, threadId, providerThread, providerTurnId, attemptId }),
      );
      const interruptedThread = yield* Ref.make<OrchestrationV2ProviderThread | null>(null);
      const interruptCount = yield* Ref.make(0);
      const providerSession = {
        id: oldSessionId,
        driver,
        providerInstanceId,
        status: "running" as const,
        cwd: "/workspace",
        model: modelSelection.model,
        capabilities: CodexProviderCapabilitiesV2,
        createdAt: now,
        updatedAt: now,
        lastError: null,
      };
      const runtime: ProviderAdapter.ProviderAdapterV2SessionRuntime = {
        instanceId: providerInstanceId,
        driver,
        providerSessionId: oldSessionId,
        providerSession,
        events: Stream.empty,
        ensureThread: () => Effect.die("unused ensureThread"),
        resumeThread: () => Effect.die("unused resumeThread"),
        startTurn: () => Effect.die("unused startTurn"),
        steerTurn: () => Effect.die("unused steerTurn"),
        interruptTurn: ({ providerThread: target }) =>
          Effect.all(
            [
              Ref.update(interruptCount, (count) => count + 1),
              Ref.set(interruptedThread, target),
              Ref.update(projection, (current) => ({
                ...current,
                providerTurns: current.providerTurns.map((turn) =>
                  turn.id === providerTurnId
                    ? { ...turn, status: "interrupted" as const, completedAt: now }
                    : turn,
                ),
              })),
            ],
            { discard: true },
          ),
        respondToRuntimeRequest: () => Effect.die("unused respondToRuntimeRequest"),
        readThreadSnapshot: () => Effect.die("unused readThreadSnapshot"),
        rollbackThread: () => Effect.die("unused rollbackThread"),
        forkThread: () => Effect.die("unused forkThread"),
      };
      const layerProjection = Layer.succeed(
        ProjectionStore.ProjectionStoreV2,
        ProjectionStore.ProjectionStoreV2.of({
          listMcpThreadPage: () => Effect.die("unused listMcpThreadPage"),
          apply: () => Effect.void,
          setCompletionNotification: () => Effect.die("unused notification setter"),
          recordNotificationCompletions: () => Effect.die("unused notification cursor"),
          getLaunchedPendingQuestions: () => Effect.die("Unused launched question query"),
          getQuestionEscalationCandidates: () =>
            Effect.die("unused getQuestionEscalationCandidates"),
          getServerActivity: () => Effect.die("unused getServerActivity"),
          getServerActivityBlockers: () => Effect.die("unused getServerActivityBlockers"),
          getIgnoredActivity: () => Effect.die("unused getIgnoredActivity"),
          getLimitRecoveryCandidates: () => Effect.die("unused getLimitRecoveryCandidates"),
          getShellSnapshot: () => Effect.die("unused getShellSnapshot"),
          getAgentAwarenessSnapshot: () => Effect.die("unused getAgentAwarenessSnapshot"),
          listActiveSubagentThreadIds: () => Effect.die("unused listActiveSubagentThreadIds"),
          countThreads: () => Effect.die("unused countThreads"),
          listLaunchEdges: () => Effect.die("unused listLaunchEdges"),
          listActiveShellIndex: () => Effect.die("unused listActiveShellIndex"),
          listOlderSettledThreads: () => Effect.die("unused listOlderSettledThreads"),
          readShellSnapshot: () => Effect.die("unused readShellSnapshot"),
          getThreadShell: () => Effect.die("unused getThreadShell"),
          getThreadNewestRun: () => Effect.die("unused getThreadNewestRun"),
          findGuestShareThreadId: () => Effect.die("unused findGuestShareThreadId"),
          findThread: () => Ref.get(projection).pipe(Effect.map((state) => state.thread)),
          getThread: () => Ref.get(projection).pipe(Effect.map((state) => state.thread)),
          getSettlementCandidates: () => Effect.die("unused getSettlementCandidates"),
          getThreadsWithPullRequests: () => Effect.die("unused getThreadsWithPullRequests"),
          getThreadWorktreePaths: () => Effect.die("unused getThreadWorktreePaths"),
          getThreadIdsSharingWorktree: () => Effect.die("unused getThreadIdsSharingWorktree"),
          getThreadProjection: () => Effect.die("control effects must not load transcript"),
          getTurnStartContext: () => Effect.die("unused"),
          getTurnStartHistory: () => Effect.die("unused"),
          getRuntimeRecoveryProjection: () => Effect.die("unused getRuntimeRecoveryProjection"),
          getPlan: () => Effect.die("unused"),
          hasUnpairedRunInterruptRequest: () => Effect.die("unused interrupt read"),
          getThreadAttachmentIds: () => Effect.die("Unused attachment lookup"),
          searchThread: () => Effect.die("unused"),
          searchThreadStream: () => Stream.empty,
          getThreadHistoryPage: () => Effect.die("unused"),
          getTimelinePage: () => Effect.die("Unused timeline read"),
          getMessageCount: () => Effect.die("unused message count"),
          hasPendingDelegatedCompletion: () => Effect.die("unused hasPendingDelegatedCompletion"),
          getTranscriptByteFloor: () => Effect.die("unused transcript byte floor"),
          getSubagentCount: () => Effect.die("unused subagent count"),
          listAppOwnedChildThreadIds: () => Effect.die("unused listAppOwnedChildThreadIds"),
          getNextTurnItemOrdinal: () => Effect.die("unused ordinal read"),
          getMessagesById: () => Effect.die("unused getMessagesById"),
          getTurnItem: () => Effect.die("unused turn item read"),
          getReviewLedgerEntries: () => Effect.die("unused review ledger query"),
          getThreadRecords: () => Effect.die("unused record read"),
          getRunProviderRecords: () => Effect.die("unused provider read"),
          getRunCardRecords: () => Effect.die("unused card read"),
          getRuntimeRequest: () => Effect.die("unused getRuntimeRequest"),
          getRunningTurnContext: () => Effect.die("unused getRunningTurnContext"),
          getThreadProviderContext: () => Effect.die("unused getThreadProviderContext"),
          getRuntimeResponseContext: () => Effect.die("unused getRuntimeResponseContext"),
          getPendingNativeUserInputs: () => Effect.die("unused getPendingNativeUserInputs"),
          getProviderControlContext: (_threadId, target) =>
            Ref.get(projection).pipe(
              Effect.map((current) => ({
                providerThread: current.providerThreads.find(
                  (thread) => thread.id === target.providerThreadId,
                ),
                providerTurn: current.providerTurns.find(
                  (turn) => turn.id === target.providerTurnId,
                ),
                attempt: current.attempts.find((attempt) => attempt.id === target.attemptId),
                message: undefined,
                run: undefined,
              })),
            ),
          getCheckpointContext: () => Effect.die("not used"),
          getCheckpointRollbackContext: () => Effect.die("unused rollback context"),
          getCheckpointCaptureContext: () => Effect.die("not used"),
          getRunMessage: () => Effect.die("not used"),
          getRun: () => Effect.die("not used"),
          isNodeStored: () => Effect.die("not used"),
          canStartQueuedRun: () => Effect.die("not used"),
          getHeldQueuedRuns: () => Effect.die("not used"),
          getRecoveryThreadIds: () => Effect.die("unused getRecoveryThreadIds"),
          getUnreadableThreadIds: () => Effect.die("unused getUnreadableThreadIds"),
          getThreadSnapshot: () => Effect.die("unused getThreadSnapshot"),
          getThreadSnapshotWindow: () => Effect.die("unused getThreadSnapshotWindow"),
          getPullRequestSnapshot: () => Effect.die("unused getPullRequestSnapshot"),
        }),
      );
      const layerSessionManager = Layer.succeed(
        ProviderSessionManager.ProviderSessionManagerV2,
        ProviderSessionManager.ProviderSessionManagerV2.of({
          shutdown: Effect.void,
          open: () => Effect.die("unused open"),
          get: (providerSessionId) =>
            Effect.succeed(
              providerSessionId === oldSessionId ? Option.some(runtime) : Option.none(),
            ),
          isLive: (providerSessionId) => Effect.succeed(providerSessionId === oldSessionId),
          close: () => Effect.void,
          closeInstance: () => Effect.void,
          release: () => Effect.void,
          detach: () => Effect.void,
          otherWorkingThreads: () => Effect.succeed([]),
          settleTurnStart: () => Effect.void,
          releaseUnlessBusy: () => Effect.succeed(true),
        }),
      );
      const layerControl = ProviderTurnControlService.layer.pipe(
        Layer.provide(McpAppModelContext.layerEmpty),
        Layer.provide(
          Layer.mergeAll(
            layerProjection,
            layerSessionManager,
            Layer.mock(EventSink.EventSinkV2)({
              latestSequence: () => Effect.succeed(0),
              stream: () => Stream.never,
            }),
          ),
        ),
      );

      const [ordinaryInterrupt, unrelatedRestart] = yield* Effect.gen(function* () {
        const control = yield* ProviderTurnControlService.ProviderTurnControlServiceV2;
        const ordinary = yield* Effect.exit(
          control.interrupt({
            threadId,
            providerSessionId: oldSessionId,
            providerThreadId,
            providerTurnId,
          }),
        );
        const unrelated = yield* Effect.exit(
          control.interruptAndAwaitTerminal({
            threadId,
            providerSessionId: oldSessionId,
            replacementProviderSessionId: unrelatedSessionId,
            providerThreadId,
            providerTurnId,
            interruptedAttemptId: attemptId,
          }),
        );
        return [ordinary, unrelated] as const;
      }).pipe(Effect.provide(layerControl));

      assert.isTrue(Exit.isFailure(ordinaryInterrupt));
      assert.isTrue(Exit.isFailure(unrelatedRestart));
      assert.isNull(yield* Ref.get(interruptedThread));

      yield* Effect.gen(function* () {
        const control = yield* ProviderTurnControlService.ProviderTurnControlServiceV2;
        yield* control.interruptAndAwaitTerminal({
          threadId,
          providerSessionId: oldSessionId,
          replacementProviderSessionId: replacementSessionId,
          providerThreadId,
          providerTurnId,
          interruptedAttemptId: attemptId,
        });
        // A contended restart reclaims the same effect after the old turn ended.
        yield* control.interruptAndAwaitTerminal({
          threadId,
          providerSessionId: oldSessionId,
          replacementProviderSessionId: replacementSessionId,
          providerThreadId,
          providerTurnId,
          interruptedAttemptId: attemptId,
        });
      }).pipe(Effect.provide(layerControl));

      assert.equal(yield* Ref.get(interruptCount), 1);
      const interrupted = yield* Ref.get(interruptedThread);
      assert.isNotNull(interrupted);
      assert.equal(interrupted?.providerSessionId, oldSessionId);
      assert.equal(interrupted?.id, providerThreadId);
      assert.equal(interrupted?.nativeThreadRef?.nativeId, "native-thread:restart-session");
    }),
);

it.effect(
  "steers a goat-discipline mention with the guidance only for a project that keeps it on",
  () =>
    Effect.gen(function* () {
      const now = yield* DateTime.now;
      const threadId = ThreadId.make("thread:steer-skill");
      const providerSessionId = ProviderSessionId.make("provider-session:steer-skill");
      const providerThreadId = ProviderThreadId.make("provider-thread:steer-skill");
      const providerTurnId = ProviderTurnId.make("provider-turn:steer-skill");
      const attemptId = RunAttemptId.make("run-attempt:steer-skill");
      const providerThread: OrchestrationV2ProviderThread = {
        id: providerThreadId,
        driver,
        providerInstanceId,
        providerSessionId,
        appThreadId: threadId,
        ownerNodeId: null,
        nativeThreadRef: { driver, nativeId: "native-thread:steer-skill", strength: "strong" },
        nativeConversationHeadRef: null,
        status: "active",
        firstRunOrdinal: 1,
        lastRunOrdinal: 1,
        handoffIds: [],
        forkedFrom: null,
        createdAt: now,
        updatedAt: now,
      };
      const projection = makeProjection({
        now,
        threadId,
        providerThread,
        providerTurnId,
        attemptId,
      });
      const message: OrchestrationV2ConversationMessage = {
        createdBy: "user",
        creationSource: "web",
        id: MessageId.make("message:steer-skill"),
        threadId,
        runId: RunId.make("run:restart-session"),
        nodeId: null,
        role: "user",
        text: "Also check the tests $goat-discipline",
        attachments: [],
        streaming: false,
        createdAt: now,
        updatedAt: now,
      };
      const steered: Array<string> = [];
      const contexts: Array<ProviderAdapter.ProviderAdapterV2SteerInput["appContext"]> = [];
      const runtime = {
        instanceId: providerInstanceId,
        driver,
        providerSessionId,
        steerTurn: (input: ProviderAdapter.ProviderAdapterV2SteerInput) =>
          Effect.sync(() => {
            steered.push(input.message.text);
            contexts.push(input.appContext);
          }),
      } as unknown as ProviderAdapter.ProviderAdapterV2SessionRuntime;
      const layerControl = (projectSwitch: boolean | undefined) =>
        ProviderTurnControlService.layer.pipe(
          Layer.provide(
            Layer.succeed(McpAppModelContext.McpAppModelContext, {
              set: () => Effect.void,
              forThread: () =>
                Effect.succeed([
                  {
                    itemId: "item-1",
                    server: "srv",
                    tool: "tool",
                    text: "app note",
                    updatedAt: "2026-11-23T14:02:17.000Z",
                  },
                ]),
            }),
          ),
          Layer.provide(
            Layer.mergeAll(
              Layer.mock(ProjectionStore.ProjectionStoreV2)({
                getThread: () => Effect.succeed(projection.thread),
                getProviderControlContext: () =>
                  Effect.succeed({
                    providerThread,
                    providerTurn: projection.providerTurns[0],
                    attempt: projection.attempts[0],
                    message,
                    run: { id: message.runId } as OrchestrationV2Run,
                  }),
              }),
              Layer.mock(ProviderSessionManager.ProviderSessionManagerV2)({
                get: () => Effect.succeed(Option.some(runtime)),
              }),
              Layer.mock(EventSink.EventSinkV2)({
                latestSequence: () => Effect.succeed(0),
                stream: () => Stream.never,
              }),
              Layer.mock(ServerSettings.ServerSettingsService)({
                getSettings: Effect.succeed({
                  ...DEFAULT_SERVER_SETTINGS,
                  projectSettingsOverrides:
                    projectSwitch === undefined
                      ? {}
                      : {
                          [projection.thread.projectId]: {
                            builtInSkills: { "goat-discipline": { enabled: projectSwitch } },
                          },
                        },
                }),
              }),
            ),
          ),
        );
      const steer = Effect.gen(function* () {
        const control = yield* ProviderTurnControlService.ProviderTurnControlServiceV2;
        yield* control.steer({
          threadId,
          providerSessionId,
          providerThreadId,
          providerTurnId,
          messageId: message.id,
        });
      });

      yield* steer.pipe(Effect.provide(layerControl(undefined)));
      yield* steer.pipe(Effect.provide(layerControl(false)));
      yield* steer.pipe(Effect.provide(layerControl(true)));

      assert.deepStrictEqual(
        steered.map((text) => text.startsWith('<goat_skill name="goat-discipline">')),
        [true, false, true],
      );
      assert.isTrue(steered.every((text) => text.endsWith(message.text)));
      assert.deepEqual(
        contexts,
        Array.from({ length: 3 }, () => [
          { key: "mcp_app_item-1", text: "app note", updatedAt: "2026-11-23T14:02:17.000Z" },
        ]),
      );
    }),
);

const restartWaitFixture = Effect.fn("test.restartWaitFixture")(function* (
  hangRead: boolean,
  options: {
    readonly interrupt?: Effect.Effect<void>;
    readonly stream?: Stream.Stream<OrchestrationV2StoredEvent, EventSink.EventSinkV2Error>;
    readonly sessionMissing?: boolean;
  } = {},
) {
  const now = yield* DateTime.now;
  const threadId = ThreadId.make("thread:restart-wait");
  const oldSessionId = ProviderSessionId.make("session:restart-wait");
  const providerThreadId = ProviderThreadId.make("provider-thread:restart-wait");
  const providerTurnId = ProviderTurnId.make("provider-turn:restart-wait");
  const attemptId = RunAttemptId.make("attempt:restart-wait");
  const providerThread: OrchestrationV2ProviderThread = {
    id: providerThreadId,
    driver,
    providerInstanceId,
    providerSessionId: oldSessionId,
    appThreadId: threadId,
    ownerNodeId: null,
    nativeThreadRef: {
      driver,
      nativeId: "native-thread:restart-session",
      strength: "strong",
    },
    nativeConversationHeadRef: null,
    status: "not_loaded",
    firstRunOrdinal: 1,
    lastRunOrdinal: 1,
    handoffIds: [],
    forkedFrom: null,
    createdAt: now,
    updatedAt: now,
  };

  const initial = makeProjection({ now, threadId, providerThread, providerTurnId, attemptId });
  const state = yield* Ref.make(initial);
  const interrupted = yield* Deferred.make<void>();
  const readEntered = yield* Deferred.make<void>();
  const subscribed = yield* Deferred.make<void>();
  const events = yield* Queue.unbounded<OrchestrationV2StoredEvent>();
  const interruptInputs: Array<
    Parameters<ProviderAdapter.ProviderAdapterV2SessionRuntime["interruptTurn"]>[0]
  > = [];
  let reads = 0;
  const runtime: ProviderAdapter.ProviderAdapterV2SessionRuntime = {
    instanceId: providerInstanceId,
    driver,
    providerSessionId: oldSessionId,
    providerSession: {
      id: oldSessionId,
      driver,
      providerInstanceId,
      status: "running",
      cwd: "/workspace",
      model: modelSelection.model,
      capabilities: CodexProviderCapabilitiesV2,
      createdAt: now,
      updatedAt: now,
      lastError: null,
    },
    events: Stream.never,
    ensureThread: () => Effect.die("unused"),
    resumeThread: () => Effect.die("unused"),
    startTurn: () => Effect.die("unused"),
    steerTurn: () => Effect.die("unused"),
    interruptTurn: (turnInput) =>
      Effect.sync(() => {
        interruptInputs.push(turnInput);
      }).pipe(
        Effect.andThen(Deferred.succeed(interrupted, undefined)),
        Effect.andThen(options.interrupt ?? Effect.void),
      ),
    respondToRuntimeRequest: () => Effect.die("unused"),
    readThreadSnapshot: () => Effect.die("unused"),
    rollbackThread: () => Effect.die("unused"),
    forkThread: () => Effect.die("unused"),
  };
  const layer = ProviderTurnControlService.layer.pipe(
    Layer.provide(McpAppModelContext.layerEmpty),
    Layer.provide(
      Layer.mergeAll(
        Layer.mock(ProviderSessionManager.ProviderSessionManagerV2)({
          get: () => Effect.succeed(options.sessionMissing ? Option.none() : Option.some(runtime)),
        }),
        Layer.mock(ProjectionStore.ProjectionStoreV2)({
          getProviderControlContext: () =>
            Effect.gen(function* () {
              reads += 1;
              if (hangRead && reads > 1) {
                yield* Deferred.succeed(readEntered, undefined);
                return yield* Effect.never;
              }
              const current = yield* Ref.get(state);
              return {
                providerThread: current.providerThreads[0],
                providerTurn: current.providerTurns[0],
                attempt: current.attempts[0],
                message: undefined,
                run: undefined,
              };
            }),
        }),
        Layer.mock(EventSink.EventSinkV2)({
          latestSequence: () => Effect.succeed(0),
          stream: () =>
            Stream.unwrap(
              Deferred.succeed(subscribed, undefined).pipe(
                Effect.as(options.stream ?? Stream.fromQueue(events)),
              ),
            ),
        }),
      ),
    ),
  );
  const complete = Effect.gen(function* () {
    const current = yield* Ref.get(state);
    const turn = current.providerTurns[0];
    if (turn === undefined) return yield* Effect.die("fixture has no turn");
    const terminal = { ...turn, status: "interrupted" as const, completedAt: now };
    yield* Ref.set(state, { ...current, providerTurns: [terminal] });
    yield* Queue.offer(events, {
      sequence: 1,
      commandId: null,
      event: {
        id: EventId.make("event:restart-terminal"),
        threadId,
        occurredAt: now,
        type: "provider-turn.updated",
        payload: terminal,
      },
    });
  });
  return {
    layer,
    interrupted,
    readEntered,
    subscribed,
    complete,
    state,
    events,
    now,
    reads: () => reads,
    interruptInputs,
    input: {
      threadId,
      providerSessionId: oldSessionId,
      providerThreadId,
      providerTurnId,
      interruptedAttemptId: attemptId,
    },
  };
});

it.effect("restart stops waiting when terminal state cannot be read before its deadline", () =>
  Effect.gen(function* () {
    const f = yield* restartWaitFixture(true);
    const finished = yield* Deferred.make<void>();
    yield* Effect.gen(function* () {
      const control = yield* ProviderTurnControlService.ProviderTurnControlServiceV2;
      const fiber = yield* control
        .interruptAndAwaitTerminal(f.input)
        .pipe(
          Effect.exit,
          Effect.ensuring(Deferred.succeed(finished, undefined)),
          Effect.forkScoped,
        );
      yield* Deferred.await(f.readEntered);
      yield* TestClock.adjust("31 seconds");
      assert.isTrue(yield* Deferred.isDone(finished));
      assert.equal((yield* Fiber.join(fiber))._tag, "Failure");
      assert.isAtMost(f.reads(), 2);
    }).pipe(Effect.provide(f.layer));
  }).pipe(Effect.scoped),
);

it.effect("restart awaits the persisted terminal signal instead of polling projection", () =>
  Effect.gen(function* () {
    const f = yield* restartWaitFixture(false);
    const finished = yield* Deferred.make<void>();
    yield* Effect.gen(function* () {
      const control = yield* ProviderTurnControlService.ProviderTurnControlServiceV2;
      const fiber = yield* control
        .interruptAndAwaitTerminal(f.input)
        .pipe(Effect.ensuring(Deferred.succeed(finished, undefined)), Effect.forkScoped);
      yield* Deferred.await(f.interrupted);
      yield* TestClock.adjust("1 second");
      assert.isTrue(yield* Deferred.isDone(f.subscribed));
      assert.isFalse(yield* Deferred.isDone(finished));
      yield* f.complete;
      yield* Fiber.join(fiber);
      assert.isAtMost(f.reads(), 3);
    }).pipe(Effect.provide(f.layer));
  }).pipe(Effect.scoped),
);

it.effect(
  "restart rejects a hung interrupt acknowledgement without starting replacement work",
  () =>
    Effect.gen(function* () {
      const f = yield* restartWaitFixture(false, { interrupt: Effect.never });
      const started = yield* Ref.make(false);
      const finished = yield* Deferred.make<void>();
      yield* Effect.gen(function* () {
        const control = yield* ProviderTurnControlService.ProviderTurnControlServiceV2;
        const fiber = yield* control
          .interruptAndAwaitTerminal(f.input)
          .pipe(
            Effect.andThen(Ref.set(started, true)),
            Effect.flip,
            Effect.ensuring(Deferred.succeed(finished, undefined)),
            Effect.forkScoped,
          );
        yield* Deferred.await(f.interrupted);
        yield* TestClock.adjust("31 seconds");
        assert.isTrue(yield* Deferred.isDone(finished));
        const error = yield* Fiber.join(fiber);
        assert.instanceOf(error, ProviderTurnControlService.ProviderTurnControlError);
        assert.equal(error.operation, "restart");
        assert.equal(error.cause, "Provider terminal state could not be confirmed before restart.");
        assert.isFalse(yield* Ref.get(started));
      }).pipe(Effect.provide(f.layer));
    }).pipe(Effect.scoped),
);

it.effect(
  "restart rejects closed or failed terminal streams without starting replacement work",
  () =>
    Effect.gen(function* () {
      const overflow = new EventSink.EventSinkStreamError({ cause: "subscriber overflow" });
      for (const stream of [Stream.empty, Stream.fail(overflow)]) {
        const f = yield* restartWaitFixture(false, { stream });
        const started = yield* Ref.make(false);
        yield* Effect.gen(function* () {
          const control = yield* ProviderTurnControlService.ProviderTurnControlServiceV2;
          const error = yield* control
            .interruptAndAwaitTerminal(f.input)
            .pipe(Effect.andThen(Ref.set(started, true)), Effect.flip);
          assert.instanceOf(error, ProviderTurnControlService.ProviderTurnControlError);
          assert.equal(error.operation, "restart");
          assert.equal(
            error.cause,
            stream === Stream.empty
              ? "The persisted terminal event stream ended before restart."
              : overflow,
          );
          assert.isFalse(yield* Ref.get(started));
        }).pipe(Effect.provide(f.layer));
      }
    }),
);

it.effect("restart requires both exact persisted targets to be terminal", () =>
  Effect.gen(function* () {
    const f = yield* restartWaitFixture(false);
    yield* Ref.update(f.state, (current) => ({
      ...current,
      attempts: current.attempts.map((attempt) => ({
        ...attempt,
        status: "running" as const,
        completedAt: null,
      })),
    }));
    const finished = yield* Deferred.make<void>();
    yield* Effect.gen(function* () {
      const control = yield* ProviderTurnControlService.ProviderTurnControlServiceV2;
      const fiber = yield* control
        .interruptAndAwaitTerminal(f.input)
        .pipe(Effect.ensuring(Deferred.succeed(finished, undefined)), Effect.forkScoped);
      yield* Deferred.await(f.subscribed);
      yield* f.complete;
      yield* TestClock.adjust("1 second");
      assert.isFalse(yield* Deferred.isDone(finished));
      const current = yield* Ref.get(f.state);
      const attempt = current.attempts[0];
      assert.isDefined(attempt);
      if (attempt === undefined) return yield* Effect.die("fixture has no attempt");
      const terminal = { ...attempt, status: "superseded" as const, completedAt: f.now };
      yield* Ref.set(f.state, { ...current, attempts: [terminal] });
      yield* Queue.offer(f.events, {
        sequence: 2,
        commandId: null,
        event: {
          id: EventId.make("event:restart-attempt-terminal"),
          threadId: f.input.threadId,
          occurredAt: f.now,
          type: "run-attempt.updated",
          payload: terminal,
        },
      });
      yield* Fiber.join(fiber);
      assert.isTrue(yield* Deferred.isDone(finished));
    }).pipe(Effect.provide(f.layer));
  }).pipe(Effect.scoped),
);

it.effect("restart refuses a missing persisted target even after a terminal signal", () =>
  Effect.gen(function* () {
    const f = yield* restartWaitFixture(false);
    const finished = yield* Deferred.make<void>();
    yield* Effect.gen(function* () {
      const control = yield* ProviderTurnControlService.ProviderTurnControlServiceV2;
      const fiber = yield* control
        .interruptAndAwaitTerminal(f.input)
        .pipe(
          Effect.flip,
          Effect.ensuring(Deferred.succeed(finished, undefined)),
          Effect.forkScoped,
        );
      yield* Deferred.await(f.subscribed);
      yield* Ref.update(f.state, (current) => ({ ...current, attempts: [] }));
      yield* f.complete;
      yield* TestClock.adjust("1 second");
      assert.isFalse(yield* Deferred.isDone(finished));
      yield* TestClock.adjust("30 seconds");
      assert.isTrue(yield* Deferred.isDone(finished));
      assert.equal((yield* Fiber.join(fiber)).operation, "restart");
    }).pipe(Effect.provide(f.layer));
  }).pipe(Effect.scoped),
);

it.effect("restart preserves recovery without a live session", () =>
  Effect.gen(function* () {
    const f = yield* restartWaitFixture(false, { sessionMissing: true });
    yield* Effect.gen(function* () {
      const control = yield* ProviderTurnControlService.ProviderTurnControlServiceV2;
      yield* control.interruptAndAwaitTerminal(f.input);
      assert.isFalse(yield* Deferred.isDone(f.interrupted));
      assert.isFalse(yield* Deferred.isDone(f.subscribed));
    }).pipe(Effect.provide(f.layer));
  }),
);

it.effect("a missing survivor session cannot confirm that Stop succeeded", () =>
  Effect.gen(function* () {
    const f = yield* restartWaitFixture(false, { sessionMissing: true });
    yield* Ref.update(f.state, (projection) => ({
      ...projection,
      providerTurns: projection.providerTurns.map((turn) => ({
        ...turn,
        survivingRestart: { nativeStartedAt: null },
      })),
    }));
    yield* Effect.gen(function* () {
      const control = yield* ProviderTurnControlService.ProviderTurnControlServiceV2;
      const error = yield* control.interrupt(f.input).pipe(Effect.flip);
      assert.instanceOf(error, ProviderTurnControlService.ProviderTurnControlError);
      assert.include(String(error.cause), "cannot confirm");
    }).pipe(Effect.provide(f.layer));
  }),
);

it.effect("restart cannot start replacement work for a survivor with no session", () =>
  Effect.gen(function* () {
    const f = yield* restartWaitFixture(false, { sessionMissing: true });
    yield* Ref.update(f.state, (projection) => ({
      ...projection,
      providerTurns: projection.providerTurns.map((turn) => ({
        ...turn,
        survivingRestart: { nativeStartedAt: null },
      })),
    }));
    yield* Effect.gen(function* () {
      const control = yield* ProviderTurnControlService.ProviderTurnControlServiceV2;
      const error = yield* control.interruptAndAwaitTerminal(f.input).pipe(Effect.flip);
      assert.equal(error.operation, "restart");
    }).pipe(Effect.provide(f.layer));
  }),
);

it.effect("interruptAndAwaitTerminal forwards requestRuntimeRestart to session.interruptTurn", () =>
  Effect.gen(function* () {
    const f = yield* restartWaitFixture(false);
    yield* Effect.gen(function* () {
      const control = yield* ProviderTurnControlService.ProviderTurnControlServiceV2;
      const fiber = yield* control
        .interruptAndAwaitTerminal({ ...f.input, requestRuntimeRestart: true })
        .pipe(Effect.forkScoped);
      yield* Deferred.await(f.interrupted);
      yield* f.complete;
      yield* Fiber.join(fiber);
    }).pipe(Effect.provide(f.layer));
    assert.equal(f.interruptInputs.length, 1);
    assert.equal(f.interruptInputs[0]?.requestRuntimeRestart, true);
  }).pipe(Effect.scoped),
);
