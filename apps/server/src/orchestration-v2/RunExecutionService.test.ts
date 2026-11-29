import type * as Duration from "effect/Duration";
import * as Fiber from "effect/Fiber";
import * as TestClock from "effect/testing/TestClock";
import type { PendingOrchestrationEffectV2 } from "./EffectOutbox.ts";
import * as ThreadCommandExecutor from "./ThreadCommandExecutor.ts";
import { rootAppThread } from "./RunExecutionService.compactCases.ts";
import { registerCompactUnsupportedCase } from "./RunExecutionService.compactCases.ts";
import { registerAgentOomRunCases } from "./RunExecutionService.oomCases.ts";
import { AgentScope } from "@goat/shared/AgentScope";
import * as NodeSqliteClient from "@goat/shared/nodeSqliteClient";
import * as SqlClient from "effect/sql/SqlClient";
import Migration0063 from "../persistence/Migrations/092_RemoteDispatches.ts";
import Migration0065 from "../persistence/Migrations/094_RemoteDispatchQuestions.ts";
import Migration0101 from "../persistence/Migrations/123_RemoteReportInboxRunId.ts";
import * as RemoteReportInbox from "../remoteReports/RemoteReportInbox.ts";
import { framePendingReports } from "../remoteReports/reportFrame.ts";
import { assert, it } from "@effect/vitest";
import {
  CheckpointScopeId,
  ChatAttachmentId,
  ChatFileAttachment,
  CommandId,
  MessageId,
  NodeId,
  type OrchestrationV2CheckpointScope,
  type OrchestrationV2DomainEvent,
  type OrchestrationV2ExecutionNode,
  type OrchestrationV2PendingBackgroundTask,
  type OrchestrationV2ProviderThread,
  type OrchestrationV2ProviderTurn,
  type OrchestrationV2Subagent,
  type OrchestrationV2Run,
  type OrchestrationV2RunAttempt,
  type OrchestrationV2StoredEvent,
  type OrchestrationV2TurnItem,
  ProviderInstanceId,
  ProviderSessionId,
  ProviderThreadId,
  ProviderTurnId,
  RunAttemptId,
  RunId,
  ServerSettingsError,
  ThreadId,
  TurnItemId,
} from "@goat/contracts";
import * as Cause from "effect/Cause";
import * as Exit from "effect/Exit";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";
import { CodexAppServerRequestError } from "effect-codex-app-server/errors";
import { SqlError, classifySqliteError } from "effect/sql/SqlError";
import { toPersistenceSqlError } from "../persistence/Errors.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as CheckpointService from "./CheckpointService.ts";
import * as EventSink from "./EventSink.ts";
import * as IdAllocator from "@goat/provider-core/server/IdAllocator";
import * as ProviderAdapter from "@goat/provider-core/server/ProviderAdapter";
import * as ProjectionStore from "./ProjectionStore.ts";
import * as ProviderEventIngestor from "./ProviderEventIngestor.ts";
import * as StreamingCheckpointCoordinator from "./StreamingCheckpointCoordinator.ts";
import * as McpAppModelContext from "../mcpApps/McpAppModelContext.ts";
import * as PreviewAgentActivity from "../preview/PreviewAgentActivity.ts";
import * as RunExecutionService from "./RunExecutionService.ts";
import * as RunFinalizationService from "./RunFinalizationService.ts";
import {
  driver,
  layerRunExecutionTest,
  mockEventSink,
  layerTurnItemPositionsTest,
  backgroundScenarioIds,
  childThreadCreatedEvent,
  childBackgroundTurnItemEvent,
  backgroundTurnItemEvent,
  backgroundTurnItemEventForRun,
  subagentEvent,
  makeRunOwnedSubagentFixture,
  makeRunOwnedSubagentTurnItemFixture,
  makeLinkedChildTurnItemFixture,
  makeRunOwnedSubagentNodeFixture,
  makeRunOwnedSubagentChildNodeFixture,
  rootTerminalEvent,
  type BackgroundScenarioIds,
} from "./RunExecutionService.testkit.ts";

it.effect("rechecks run ownership immediately before calling the provider", () =>
  Effect.gen(function* () {
    const runExecution = yield* RunExecutionService.RunExecutionServiceV2;
    const guardCalls = yield* Ref.make(0);
    const providerStarts = yield* Ref.make(0);
    const threadId = ThreadId.make("thread:run-execution-start-guard");
    const runId = RunId.make("run:run-execution-start-guard");
    const attemptId = RunAttemptId.make("attempt:run-execution-start-guard");
    const providerThreadId = ProviderThreadId.make("provider-thread:run-execution-start-guard");
    const providerInstanceId = ProviderInstanceId.make("codex");
    const providerSessionId = ProviderSessionId.make("session:run-execution-start-guard");
    const rootNodeId = NodeId.make("node:run-execution-start-guard");
    const run = {
      id: runId,
      threadId,
      ordinal: 1,
      providerInstanceId,
    } as OrchestrationV2Run;
    const rootNode = { id: rootNodeId } as OrchestrationV2ExecutionNode;
    const providerThread = {
      id: providerThreadId,
      driver,
    } as OrchestrationV2ProviderThread;
    const attempt = {
      id: attemptId,
      providerTurnId: null,
    } as OrchestrationV2RunAttempt;
    const session = {
      events: Stream.never,
      startTurn: () => Ref.update(providerStarts, (count) => count + 1),
    } as unknown as ProviderAdapter.ProviderAdapterV2SessionRuntime;

    yield* runExecution.startRootRun({
      commandId: CommandId.make("command:run-execution-start-guard"),
      appThread: rootAppThread(threadId),
      providerSessionId,
      session,
      run,
      rootNode,
      checkpointScope: {
        id: CheckpointScopeId.make("checkpoint-scope:run-execution-start-guard"),
      } as OrchestrationV2CheckpointScope,
      providerThread,
      attempt,
      attemptId,
      providerTurnOrdinal: 1,
      shouldStartProviderTurn: () =>
        Ref.modify(guardCalls, (calls) => [calls === 0, calls + 1] as const),
      message: {
        messageId: MessageId.make("message:run-execution-start-guard"),
        text: "Do not start after ownership changes.",
        attachments: [],
        createdBy: "user",
        creationSource: "web",
      },
      modelSelection: { instanceId: providerInstanceId, model: "gpt-5.4" },
      runtimePolicy: {
        runtimeMode: "full-access",
        interactionMode: "default",
        cwd: process.cwd(),
        approvalPolicy: "never",
        sandboxPolicy: {
          type: "readOnly",
          access: { type: "fullAccess" },
          networkAccess: false,
        },
      },
    });

    assert.equal(yield* Ref.get(guardCalls), 2);
    assert.equal(yield* Ref.get(providerStarts), 0);
  }).pipe(Effect.provide(layerRunExecutionTest)),
);

it.effect("passes the thread's MCP app context to the provider under a safe key", () =>
  Effect.gen(function* () {
    const runExecution = yield* RunExecutionService.RunExecutionServiceV2;
    const started = yield* Deferred.make<ProviderAdapter.ProviderAdapterV2TurnInput>();
    const threadId = ThreadId.make("thread:run-execution-app-context");
    const providerInstanceId = ProviderInstanceId.make("codex");
    const attemptId = RunAttemptId.make("attempt:run-execution-app-context");
    const session = {
      events: Stream.never,
      startTurn: (input: ProviderAdapter.ProviderAdapterV2TurnInput) =>
        Deferred.succeed(started, input),
    } as unknown as ProviderAdapter.ProviderAdapterV2SessionRuntime;

    yield* runExecution.startRootRun({
      commandId: CommandId.make("command:run-execution-app-context"),
      appThread: rootAppThread(threadId),
      providerSessionId: ProviderSessionId.make("session:run-execution-app-context"),
      session,
      run: {
        id: RunId.make("run:run-execution-app-context"),
        threadId,
        ordinal: 1,
        providerInstanceId,
      } as OrchestrationV2Run,
      rootNode: {
        id: NodeId.make("node:run-execution-app-context"),
      } as OrchestrationV2ExecutionNode,
      checkpointScope: {
        id: CheckpointScopeId.make("checkpoint-scope:run-execution-app-context"),
      } as OrchestrationV2CheckpointScope,
      providerThread: {
        id: ProviderThreadId.make("provider-thread:run-execution-app-context"),
        driver,
      } as OrchestrationV2ProviderThread,
      attempt: { id: attemptId, providerTurnId: null } as OrchestrationV2RunAttempt,
      attemptId,
      providerTurnOrdinal: 1,
      message: {
        messageId: MessageId.make("message:run-execution-app-context"),
        text: "What is on my list?",
        attachments: [],
        createdBy: "user",
        creationSource: "web",
      },
      modelSelection: { instanceId: providerInstanceId, model: "gpt-5.4" },
      runtimePolicy: { runtimeMode: "full-access", interactionMode: "default", cwd: process.cwd() },
    });

    const input = yield* Deferred.await(started);
    assert.deepEqual(input.appContext, [
      {
        key: "mcp_app_turn-item_provider_codex_native-item_call-1",
        text: "2 overdue",
        updatedAt: "2026-11-23T14:02:17.000Z",
      },
    ]);
  }).pipe(
    Effect.provide(
      RunExecutionService.layer.pipe(
        Layer.provide(
          Layer.mergeAll(
            RemoteReportInbox.layerEmpty,
            PreviewAgentActivity.layer,
            Layer.mock(McpAppModelContext.McpAppModelContext)({
              forThread: () =>
                Effect.succeed([
                  {
                    itemId: "turn-item:provider:codex:native-item:call-1",
                    server: "my tools>",
                    tool: "list",
                    text: "2 overdue",
                    updatedAt: "2026-11-23T14:02:17.000Z",
                  },
                ]),
            }),
            Layer.mock(CheckpointService.CheckpointServiceV2)({
              captureBaseline: () => Effect.void,
            }),
            layerTurnItemPositionsTest,
            mockEventSink({}),
            Layer.merge(IdAllocator.layer, ThreadCommandExecutor.layer),
            Layer.mock(ProviderEventIngestor.ProviderEventIngestorV2)({
              ingestNormalized: () => Effect.succeed([]),
            }),
            ServerSettings.layerTest(),
          ),
        ),
      ),
    ),
  ),
);

it.effect("fails the run when its ownership check cannot be read before calling the provider", () =>
  Effect.gen(function* () {
    const guardCalls = yield* Ref.make(0);
    const providerStarts = yield* Ref.make(0);
    const writes = yield* Ref.make<ReadonlyArray<OrchestrationV2DomainEvent>>([]);
    const threadId = ThreadId.make("thread:run-execution-start-guard-read");
    const runId = RunId.make("run:run-execution-start-guard-read");
    const attemptId = RunAttemptId.make("attempt:run-execution-start-guard-read");
    const providerInstanceId = ProviderInstanceId.make("codex");
    const layerTest = RunExecutionService.layer.pipe(
      Layer.provide(
        Layer.mergeAll(
          McpAppModelContext.layerEmpty,
          RemoteReportInbox.layerEmpty,
          PreviewAgentActivity.layer,
          Layer.mock(CheckpointService.CheckpointServiceV2)({ captureBaseline: () => Effect.void }),
          layerTurnItemPositionsTest,
          mockEventSink({
            writeIfRunCurrent: (input) =>
              Ref.update(writes, (current) => [...current, ...input.events]).pipe(
                Effect.as({ committed: true, storedEvents: [] }),
              ),
          }),
          Layer.merge(IdAllocator.layer, ThreadCommandExecutor.layer),
          Layer.mock(ProviderEventIngestor.ProviderEventIngestorV2)({
            ingestNormalized: () => Effect.succeed([]),
          }),
          ServerSettings.layerTest(),
        ),
      ),
    );

    yield* Effect.gen(function* () {
      const runExecution = yield* RunExecutionService.RunExecutionServiceV2;
      yield* runExecution.startRootRun({
        commandId: CommandId.make("command:run-execution-start-guard-read"),
        appThread: rootAppThread(threadId),
        providerSessionId: ProviderSessionId.make("session:run-execution-start-guard-read"),
        session: {
          events: Stream.never,
          startTurn: () => Ref.update(providerStarts, (count) => count + 1),
        } as unknown as ProviderAdapter.ProviderAdapterV2SessionRuntime,
        run: { id: runId, threadId, ordinal: 1, providerInstanceId } as OrchestrationV2Run,
        rootNode: {
          id: NodeId.make("node:run-execution-start-guard-read"),
        } as OrchestrationV2ExecutionNode,
        checkpointScope: {
          id: CheckpointScopeId.make("checkpoint-scope:run-execution-start-guard-read"),
        } as OrchestrationV2CheckpointScope,
        providerThread: {
          id: ProviderThreadId.make("provider-thread:run-execution-start-guard-read"),
          driver,
        } as OrchestrationV2ProviderThread,
        attempt: { id: attemptId, providerTurnId: null } as OrchestrationV2RunAttempt,
        attemptId,
        providerTurnOrdinal: 1,
        shouldStartProviderTurn: () =>
          Ref.getAndUpdate(guardCalls, (calls) => calls + 1).pipe(
            Effect.flatMap((calls) =>
              calls === 0
                ? Effect.succeed(true)
                : Effect.fail(
                    new ProjectionStore.ProjectionStoreReadError({
                      threadId,
                      cause: "database unavailable",
                    }),
                  ),
            ),
          ),
        shouldFinalizeRun: () =>
          Effect.fail(
            new ProjectionStore.ProjectionStoreReadError({
              threadId,
              cause: "database unavailable",
            }),
          ),
        message: {
          messageId: MessageId.make("message:run-execution-start-guard-read"),
          text: "Start while the store is down.",
          attachments: [],
          createdBy: "user",
          creationSource: "web",
        },
        modelSelection: { instanceId: providerInstanceId, model: "gpt-5.4" },
        runtimePolicy: {
          runtimeMode: "full-access",
          interactionMode: "default",
          cwd: process.cwd(),
          approvalPolicy: "never",
          sandboxPolicy: {
            type: "readOnly",
            access: { type: "fullAccess" },
            networkAccess: false,
          },
        },
      });
    }).pipe(Effect.provide(layerTest));

    assert.equal(yield* Ref.get(guardCalls), 2);
    assert.equal(yield* Ref.get(providerStarts), 0);
    const runUpdate = (yield* Ref.get(writes)).find((event) => event.type === "run.updated");
    assert.equal(
      runUpdate?.type === "run.updated" ? runUpdate.payload.status : undefined,
      "failed",
    );
  }),
);

it.effect(
  "dispatches only attachment-free compact commands through the native compaction path",
  () =>
    Effect.gen(function* () {
      const runExecution = yield* RunExecutionService.RunExecutionServiceV2;
      const calls: Array<string> = [];
      let refreshes = 0;
      const refreshMemoryContext = () =>
        Effect.sync(() => {
          refreshes++;
          return undefined;
        });
      const attachment = ChatFileAttachment.make({
        type: "file",
        id: ChatAttachmentId.make("compact-file-12345678-1234-1234-1234-123456789abc"),
        name: "notes.txt",
        mimeType: "text/plain",
        sizeBytes: 1,
      });
      const cases = [
        { text: " /compact ", attachments: [], expected: "compact" },
        { text: "/compact", attachments: [attachment], expected: "prompt" },
        { text: "Continue the work", attachments: [], expected: "prompt" },
        { text: "saved cloud prompt", attachments: [], expected: "observation", reattach: true },
      ];
      for (const [index, testCase] of cases.entries()) {
        const threadId = ThreadId.make(`thread:compact-routing:${index}`);
        const attemptId = RunAttemptId.make(`attempt:compact-routing:${index}`);
        yield* runExecution.startRootRun({
          commandId: CommandId.make(`command:compact-routing:${index}`),
          refreshMemoryContext,
          reattach: "reattach" in testCase,
          appThread: rootAppThread(threadId),
          providerSessionId: ProviderSessionId.make(`session:compact-routing:${index}`),
          session: {
            events: Stream.never,
            resumeTurn: (
              input: Parameters<
                NonNullable<ProviderAdapter.ProviderAdapterV2SessionRuntime["resumeTurn"]>
              >[0],
            ) =>
              Effect.sync(() => {
                assert.isUndefined(
                  (input as unknown as { refreshMemoryContext?: unknown }).refreshMemoryContext,
                );
                calls.push("observation");
              }),
            startTurn: (input: ProviderAdapter.ProviderAdapterV2TurnInput) =>
              input.refreshMemoryContext!().pipe(
                Effect.andThen(
                  Effect.sync(() => {
                    calls.push("prompt");
                  }),
                ),
              ),
            compactThread: (input: ProviderAdapter.ProviderAdapterV2TurnInput) =>
              input.refreshMemoryContext!().pipe(
                Effect.andThen(
                  Effect.sync(() => {
                    calls.push("compact");
                  }),
                ),
              ),
          } as unknown as ProviderAdapter.ProviderAdapterV2SessionRuntime,
          run: {
            id: RunId.make(`run:compact-routing:${index}`),
            threadId,
            ordinal: 1,
            providerInstanceId: ProviderInstanceId.make("codex"),
          } as OrchestrationV2Run,
          rootNode: {
            id: NodeId.make(`node:compact-routing:${index}`),
          } as OrchestrationV2ExecutionNode,
          checkpointScope: {
            id: CheckpointScopeId.make(`checkpoint:compact-routing:${index}`),
          } as OrchestrationV2CheckpointScope,
          providerThread: {
            id: ProviderThreadId.make(`provider-thread:compact-routing:${index}`),
            driver,
          } as OrchestrationV2ProviderThread,
          attempt: { id: attemptId, providerTurnId: null } as OrchestrationV2RunAttempt,
          attemptId,
          providerTurnOrdinal: 1,
          message: {
            messageId: MessageId.make(`message:compact-routing:${index}`),
            text: testCase.text,
            attachments: testCase.attachments,
            createdBy: "user",
            creationSource: "web",
          },
          modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5.4" },
          runtimePolicy: {
            runtimeMode: "full-access",
            interactionMode: "default",
            cwd: process.cwd(),
            approvalPolicy: "never",
            sandboxPolicy: {
              type: "readOnly",
              access: { type: "fullAccess" },
              networkAccess: false,
            },
          },
        });
      }
      assert.equal(refreshes, 3);
      assert.deepEqual(
        calls,
        cases.map((testCase) => testCase.expected),
      );
    }).pipe(Effect.provide(layerRunExecutionTest)),
);

it.effect.each(["fails", "completes after opening the session"] as const)(
  "starts the provider after baseline capture %s",
  (scenario) =>
    Effect.gen(function* () {
      const threadId = ThreadId.make("thread:run-execution-baseline-failure");
      const runId = RunId.make("run:run-execution-baseline-failure");
      const attemptId = RunAttemptId.make("attempt:run-execution-baseline-failure");
      const providerThreadId = ProviderThreadId.make(
        "provider-thread:run-execution-baseline-failure",
      );
      const providerInstanceId = ProviderInstanceId.make("codex");
      const providerSessionId = ProviderSessionId.make("session:run-execution-baseline-failure");
      const rootNodeId = NodeId.make("node:run-execution-baseline-failure");
      const checkpointScope = {
        id: CheckpointScopeId.make("checkpoint-scope:run-execution-baseline-failure"),
      } as OrchestrationV2CheckpointScope;
      const providerStarts = yield* Ref.make(0);
      const capturing = yield* Deferred.make<void>();
      const sessionOpened = yield* Deferred.make<void>();
      const captured = yield* Deferred.make<void>();
      const writes = yield* Ref.make<
        ReadonlyArray<{
          events: ReadonlyArray<OrchestrationV2DomainEvent>;
          effects: ReadonlyArray<PendingOrchestrationEffectV2>;
        }>
      >([]);
      const layerTest = RunExecutionService.layer.pipe(
        Layer.provide(
          Layer.mergeAll(
            McpAppModelContext.layerEmpty,
            RemoteReportInbox.layerEmpty,
            PreviewAgentActivity.layer,
            Layer.mock(CheckpointService.CheckpointServiceV2)({
              captureBaseline: () =>
                scenario !== "fails"
                  ? Deferred.succeed(capturing, undefined).pipe(
                      Effect.andThen(Deferred.await(sessionOpened)),
                      Effect.andThen(Deferred.succeed(captured, undefined)),
                    )
                  : Effect.fail(
                      new CheckpointService.CheckpointBaselineCaptureError({
                        scopeId: checkpointScope.id,
                        ordinalWithinScope: 0,
                        cause: new Error("VCS process timed out"),
                      }),
                    ),
            }),
            layerTurnItemPositionsTest,
            mockEventSink({
              writeWithEffects: (input) =>
                Ref.update(writes, (current) => [
                  ...current,
                  { events: input.events, effects: input.effects },
                ]).pipe(Effect.as([])),
            }),
            Layer.merge(IdAllocator.layer, ThreadCommandExecutor.layer),
            Layer.mock(ProviderEventIngestor.ProviderEventIngestorV2)({
              ingestNormalized: () => Effect.succeed([]),
            }),
            ServerSettings.layerTest(),
          ),
        ),
      );

      yield* Effect.gen(function* () {
        const runExecution = yield* RunExecutionService.RunExecutionServiceV2;
        const run = { id: runId, threadId, ordinal: 1, providerInstanceId } as OrchestrationV2Run;
        const baseline =
          scenario === "fails"
            ? undefined
            : yield* runExecution.forkBaseline({ run, checkpointScope });
        if (baseline !== undefined) {
          yield* Deferred.await(capturing);
          assert.equal(yield* Ref.get(providerStarts), 0);
        }
        const started = runExecution.startRootRun({
          ...(baseline === undefined ? {} : { baseline }),
          commandId: CommandId.make("command:run-execution-baseline-failure"),
          appThread: rootAppThread(threadId),
          providerSessionId,
          session: {
            events: Stream.never,
            startTurn: () =>
              Effect.gen(function* () {
                if (scenario !== "fails") assert.isTrue(yield* Deferred.isDone(captured));
                yield* Ref.update(providerStarts, (count) => count + 1);
              }),
          } as unknown as ProviderAdapter.ProviderAdapterV2SessionRuntime,
          run,
          rootNode: { id: rootNodeId } as OrchestrationV2ExecutionNode,
          checkpointScope,
          providerThread: {
            id: providerThreadId,
            driver,
          } as OrchestrationV2ProviderThread,
          attempt: {
            id: attemptId,
            providerTurnId: null,
          } as OrchestrationV2RunAttempt,
          attemptId,
          providerTurnOrdinal: 1,
          message: {
            messageId: MessageId.make("message:run-execution-baseline-failure"),
            text: "Start the provider without a baseline.",
            attachments: [],
            createdBy: "user",
            creationSource: "web",
          },
          modelSelection: { instanceId: providerInstanceId, model: "gpt-5.4" },
          runtimePolicy: {
            runtimeMode: "full-access",
            interactionMode: "default",
            cwd: process.cwd(),
            approvalPolicy: "never",
            sandboxPolicy: {
              type: "readOnly",
              access: { type: "fullAccess" },
              networkAccess: false,
            },
          },
        });
        if (baseline === undefined) yield* started;
        else {
          const prompting = yield* Effect.forkChild(started, { startImmediately: true });
          yield* Deferred.succeed(sessionOpened, undefined);
          yield* Fiber.join(prompting);
        }
      }).pipe(Effect.provide(layerTest));

      assert.equal(yield* Ref.get(providerStarts), 1);

      const events = (yield* Ref.get(writes)).flatMap((write) => [...write.events]);
      const failedEvent = events.find(
        (event) =>
          (event.type === "run.updated" ||
            event.type === "run-attempt.updated" ||
            event.type === "node.updated") &&
          event.payload.status === "failed",
      );
      assert.isUndefined(failedEvent);
      const errorItem = events.find(
        (event) => event.type === "turn-item.updated" && event.payload.type === "error",
      );
      assert.isUndefined(errorItem);
    }),
);

it.effect.each(["failure", "interruption", "stale-attempt", "start-guard"] as const)(
  "handles %s before the provider turn starts",
  (scenario) =>
    Effect.gen(function* () {
      const threadId = ThreadId.make("thread:run-execution-settings-failure");
      const runId = RunId.make("run:run-execution-settings-failure");
      const attemptId = RunAttemptId.make("attempt:run-execution-settings-failure");
      const providerInstanceId = ProviderInstanceId.make("codex");
      const providerSessionId = ProviderSessionId.make("session:run-execution-settings-failure");
      const providerThreadId = ProviderThreadId.make(
        "provider-thread:run-execution-settings-failure",
      );
      const rootNodeId = NodeId.make("node:run-execution-settings-failure");
      const checkpointScope = {
        id: CheckpointScopeId.make("checkpoint-scope:run-execution-settings-failure"),
      } as OrchestrationV2CheckpointScope;
      const providerStarts = yield* Ref.make(0);
      const refreshes = yield* Ref.make(0);
      const guardedWrites = yield* Ref.make(0);
      const writes = yield* Ref.make<ReadonlyArray<ReadonlyArray<OrchestrationV2DomainEvent>>>([]);
      const layerTest = RunExecutionService.layer.pipe(
        Layer.provide(
          Layer.mergeAll(
            McpAppModelContext.layerEmpty,
            RemoteReportInbox.layerEmpty,
            PreviewAgentActivity.layer,
            Layer.mock(CheckpointService.CheckpointServiceV2)({
              captureBaseline: () =>
                scenario === "start-guard" ? Effect.void : Effect.die("not reached"),
            }),
            layerTurnItemPositionsTest,
            mockEventSink({
              writeIfRunCurrent: (input) =>
                Effect.gen(function* () {
                  assert.equal(input.threadId, threadId);
                  assert.equal(input.runId, runId);
                  assert.equal(input.activeAttemptId, attemptId);
                  assert.equal(input.expectedStatus, "running");
                  yield* Ref.update(guardedWrites, (count) => count + 1);
                  if (scenario === "stale-attempt") {
                    return { committed: false, storedEvents: [] };
                  }
                  yield* Ref.update(writes, (current) => [...current, input.events]);
                  return { committed: true, storedEvents: [] };
                }),
            }),
            Layer.merge(IdAllocator.layer, ThreadCommandExecutor.layer),
            Layer.mock(ProviderEventIngestor.ProviderEventIngestorV2)({
              ingestNormalized: () => Effect.succeed([]),
            }),
            scenario === "start-guard"
              ? ServerSettings.layerTest()
              : Layer.mock(ServerSettings.ServerSettingsService)({
                  getSettings:
                    scenario === "interruption"
                      ? Effect.interrupt
                      : Effect.fail(
                          new ServerSettingsError({
                            settingsPath: "<test>",
                            operation: "read-file",
                            cause: new Error("settings read failed"),
                          }),
                        ),
                }),
            Layer.succeed(RunFinalizationService.RunFinalizationObserver, {
              refresh: () => Effect.void,
              refreshAfterTurn: () => Ref.update(refreshes, (count) => count + 1),
            }),
          ),
        ),
      );

      const result = yield* Effect.gen(function* () {
        const runExecution = yield* RunExecutionService.RunExecutionServiceV2;
        yield* runExecution.startRootRun({
          commandId: CommandId.make("command:run-execution-settings-failure"),
          appThread: rootAppThread(threadId),
          providerSessionId,
          session: {
            events: Stream.never,
            startTurn: () => Ref.update(providerStarts, (count) => count + 1),
          } as unknown as ProviderAdapter.ProviderAdapterV2SessionRuntime,
          run: {
            id: runId,
            threadId,
            ordinal: 1,
            providerInstanceId,
            status: "running",
          } as OrchestrationV2Run,
          rootNode: { id: rootNodeId, status: "running" } as OrchestrationV2ExecutionNode,
          checkpointScope,
          providerThread: {
            id: providerThreadId,
            driver,
          } as OrchestrationV2ProviderThread,
          attempt: {
            id: attemptId,
            providerTurnId: null,
            status: "running",
          } as OrchestrationV2RunAttempt,
          attemptId,
          providerTurnOrdinal: 1,
          ...(scenario === "start-guard"
            ? { shouldStartProviderTurn: () => Effect.succeed(false) }
            : {}),
          message: {
            messageId: MessageId.make("message:run-execution-settings-failure"),
            text: "Start after settings fail.",
            attachments: [],
            createdBy: "user",
            creationSource: "web",
          },
          modelSelection: { instanceId: providerInstanceId, model: "gpt-5.4" },
          runtimePolicy: {
            runtimeMode: "full-access",
            interactionMode: "default",
            cwd: process.cwd(),
            approvalPolicy: "never",
            sandboxPolicy: {
              type: "readOnly",
              access: { type: "fullAccess" },
              networkAccess: false,
            },
          },
        });
      }).pipe(Effect.provide(layerTest), Effect.exit);

      assert.equal(yield* Ref.get(providerStarts), 0);
      const events = (yield* Ref.get(writes)).flat();
      if (scenario === "interruption") {
        assert.isTrue(Exit.isFailure(result));
        if (Exit.isFailure(result)) assert.isTrue(Cause.hasInterruptsOnly(result.cause));
        assert.equal(yield* Ref.get(guardedWrites), 0);
        assert.equal(yield* Ref.get(refreshes), 0);
        assert.isEmpty(events);
        return;
      }
      assert.isTrue(Exit.isSuccess(result));
      if (scenario === "start-guard") {
        assert.equal(yield* Ref.get(guardedWrites), 0);
        assert.equal(yield* Ref.get(refreshes), 0);
        assert.isEmpty(events);
        return;
      }
      assert.equal(yield* Ref.get(guardedWrites), 1);
      if (scenario === "stale-attempt") {
        assert.equal(yield* Ref.get(refreshes), 0);
        assert.isEmpty(events);
        return;
      }
      assert.equal(yield* Ref.get(refreshes), 1);
      assert.deepEqual(
        events
          .filter(
            (event) =>
              event.type === "run.updated" ||
              event.type === "run-attempt.updated" ||
              event.type === "node.updated",
          )
          .map((event) => event.payload.status),
        ["failed", "failed", "failed"],
      );
      const errorItem = events.find(
        (event) => event.type === "turn-item.updated" && event.payload.type === "error",
      );
      assert.isDefined(errorItem);
      if (errorItem?.type === "turn-item.updated" && errorItem.payload.type === "error") {
        assert.equal(errorItem.payload.failure.message, "Run preparation failed.");
      }
    }),
);

it.effect("ingests new member threads of an owned child after the root turn terminalizes", () =>
  Effect.gen(function* () {
    const threadId = ThreadId.make("thread:run-execution-late-child");
    const childThreadId = ThreadId.make("thread:run-execution-late-child:child");
    const memberThreadId = ThreadId.make("thread:run-execution-late-child:member");
    const runId = RunId.make("run:run-execution-late-child");
    const attemptId = RunAttemptId.make("attempt:run-execution-late-child");
    const providerInstanceId = ProviderInstanceId.make("codex");
    const providerSessionId = ProviderSessionId.make("session:run-execution-late-child");
    const providerThreadId = ProviderThreadId.make("provider-thread:run-execution-late-child");
    const childProviderThreadId = ProviderThreadId.make(
      "provider-thread:run-execution-late-child:child",
    );
    const rootProviderTurnId = ProviderTurnId.make("provider-turn:run-execution-late-child");
    const childProviderTurnId = ProviderTurnId.make("provider-turn:run-execution-late-child:child");
    const rootNodeId = NodeId.make("node:run-execution-late-child");
    const childNodeId = NodeId.make("node:run-execution-late-child:child");
    const subagentNodeId = NodeId.make("node:run-execution-late-child:subagent");
    const childMessageIngested = yield* Deferred.make<void>();
    const order = yield* Ref.make<ReadonlyArray<string>>([]);
    const origins = yield* Ref.make<ReadonlyArray<readonly [string, unknown]>>([]);
    const layerTest = RunExecutionService.layer.pipe(
      Layer.provide(
        Layer.mergeAll(
          McpAppModelContext.layerEmpty,
          RemoteReportInbox.layerEmpty,
          PreviewAgentActivity.layer,
          Layer.mock(CheckpointService.CheckpointServiceV2)({ captureBaseline: () => Effect.void }),
          layerTurnItemPositionsTest,
          mockEventSink({
            write: () => Effect.succeed([]),
            writeWithEffects: (input) =>
              Effect.gen(function* () {
                if (
                  input.events.some(
                    (event) => event.type === "run.updated" && event.runId === runId,
                  )
                ) {
                  yield* Ref.update(order, (current) => [...current, "root-finalized"]);
                }
                return [];
              }),
            writeIfRunCurrent: () => Effect.succeed({ committed: true, storedEvents: [] }),
          }),
          Layer.merge(IdAllocator.layer, ThreadCommandExecutor.layer),
          Layer.mock(ProviderEventIngestor.ProviderEventIngestorV2)({
            ingestNormalized: (input) =>
              Effect.gen(function* () {
                const eventType = input.event.type;
                yield* Ref.update(origins, (current) => [
                  ...current,
                  [eventType, input.analyticsContext?.origin] as const,
                ]);
                if (
                  input.event.type === "app_thread.created" &&
                  input.event.appThread.id === memberThreadId
                ) {
                  yield* Ref.update(order, (current) => [...current, "member-thread"]);
                }
                if (
                  input.event.type === "message.updated" &&
                  input.event.message.threadId === memberThreadId
                ) {
                  yield* Ref.update(order, (current) => [...current, "child-message"]);
                  yield* Deferred.succeed(childMessageIngested, undefined).pipe(Effect.ignore);
                }
                return [];
              }),
          }),
          ServerSettings.layerTest(),
        ),
      ),
    );
    const events: ReadonlyArray<ProviderAdapter.ProviderAdapterV2Event> = [
      {
        type: "app_thread.created",
        driver,
        appThread: {
          id: childThreadId,
          lineage: {
            parentThreadId: threadId,
            relationshipToParent: "subagent",
            rootThreadId: threadId,
          },
        },
      } as ProviderAdapter.ProviderAdapterV2Event,
      {
        type: "provider_thread.updated",
        driver,
        providerThread: {
          id: childProviderThreadId,
          appThreadId: childThreadId,
        },
      } as ProviderAdapter.ProviderAdapterV2Event,
      {
        type: "subagent.updated",
        driver,
        subagent: {
          ...makeRunOwnedSubagentFixture({
            ids: backgroundScenarioIds("run-execution-late-child"),
            providerInstanceId,
            childThreadId,
            driver,
            status: "running",
          }),
          workflow: {
            phases: [],
            agents: [
              { index: 0, label: "Reviewer", state: "running", childThreadId: memberThreadId },
            ],
          },
        },
      },
      {
        type: "provider_turn.updated",
        driver,
        threadId: childThreadId,
        providerTurn: {
          id: childProviderTurnId,
          providerThreadId: childProviderThreadId,
          nodeId: childNodeId,
          runAttemptId: null,
          status: "running",
        },
      } as ProviderAdapter.ProviderAdapterV2Event,
      {
        type: "turn.terminal",
        driver,
        providerThreadId,
        providerTurnId: rootProviderTurnId,
        runOrdinal: 1,
        status: "completed",
        failure: null,
        threadDisposition: "reusable",
      },
      {
        type: "app_thread.created",
        driver,
        appThread: {
          id: memberThreadId,
          lineage: {
            parentThreadId: childThreadId,
            relationshipToParent: "subagent",
            rootThreadId: threadId,
          },
        },
      } as ProviderAdapter.ProviderAdapterV2Event,
      {
        type: "message.updated",
        driver,
        message: {
          id: MessageId.make("message:run-execution-late-child:child"),
          threadId: memberThreadId,
          runId: null,
          nodeId: childNodeId,
          role: "assistant",
          text: "Hello.",
          streaming: false,
        },
      } as ProviderAdapter.ProviderAdapterV2Event,
      {
        type: "provider_turn.updated",
        driver,
        threadId: childThreadId,
        providerTurn: {
          id: childProviderTurnId,
          providerThreadId: childProviderThreadId,
          nodeId: childNodeId,
          runAttemptId: null,
          status: "completed",
        },
      } as ProviderAdapter.ProviderAdapterV2Event,
      {
        type: "subagent.updated",
        driver,
        subagent: {
          id: subagentNodeId,
          threadId,
          runId,
          status: "completed",
        },
      } as ProviderAdapter.ProviderAdapterV2Event,
    ];

    yield* Effect.gen(function* () {
      const runExecution = yield* RunExecutionService.RunExecutionServiceV2;
      yield* runExecution.startRootRun({
        commandId: CommandId.make("command:run-execution-late-child"),
        appThread: rootAppThread(threadId),
        providerSessionId,
        session: {
          events: Stream.fromIterable(events),
          startTurn: () => Effect.void,
        } as unknown as ProviderAdapter.ProviderAdapterV2SessionRuntime,
        run: {
          id: runId,
          threadId,
          ordinal: 1,
          providerInstanceId,
        } as OrchestrationV2Run,
        rootNode: { id: rootNodeId } as OrchestrationV2ExecutionNode,
        checkpointScope: {
          id: CheckpointScopeId.make("checkpoint-scope:run-execution-late-child"),
        } as OrchestrationV2CheckpointScope,
        providerThread: {
          id: providerThreadId,
          driver,
        } as OrchestrationV2ProviderThread,
        attempt: {
          id: attemptId,
          providerTurnId: rootProviderTurnId,
        } as OrchestrationV2RunAttempt,
        attemptId,
        providerTurnOrdinal: 1,
        message: {
          messageId: MessageId.make("message:run-execution-late-child:user"),
          text: "Spawn a child and finish.",
          attachments: [],
          createdBy: "user",
          creationSource: "web",
        },
        modelSelection: { instanceId: providerInstanceId, model: "gpt-5.4" },
        runtimePolicy: {
          runtimeMode: "full-access",
          interactionMode: "default",
          cwd: process.cwd(),
          approvalPolicy: "never",
          sandboxPolicy: {
            type: "readOnly",
            access: { type: "fullAccess" },
            networkAccess: false,
          },
        },
      });
    }).pipe(Effect.provide(layerTest));

    const observed = yield* Deferred.await(childMessageIngested).pipe(
      Effect.timeoutOption("2 seconds"),
    );
    assert.isTrue(Option.isSome(observed), "child message was not ingested after root terminal");
    assert.deepEqual(yield* Ref.get(order), ["root-finalized", "member-thread", "child-message"]);
    // The run's message started the root; the parent agent started the child's turn.
    const recorded = yield* Ref.get(origins);
    assert.deepEqual(recorded[0], [
      "app_thread.created",
      { createdBy: "user", creationSource: "web", scheduled: false, subagent: false },
    ]);
    assert.deepEqual(
      recorded.find(([type]) => type === "provider_turn.updated"),
      [
        "provider_turn.updated",
        { createdBy: "agent", creationSource: "provider", scheduled: false, subagent: true },
      ],
    );
  }),
);

it.effect("ends a nested native subagent and its thread when the root run is interrupted", () =>
  Effect.gen(function* () {
    const key = "run-execution-nested-native";
    const threadId = ThreadId.make(`thread:${key}`);
    const childThreadId = ThreadId.make(`thread:${key}:child`);
    const grandchildThreadId = ThreadId.make(`thread:${key}:grandchild`);
    const runId = RunId.make(`run:${key}`);
    const attemptId = RunAttemptId.make(`attempt:${key}`);
    const providerInstanceId = ProviderInstanceId.make("codex");
    const providerThreadId = ProviderThreadId.make(`provider-thread:${key}`);
    const rootProviderTurnId = ProviderTurnId.make(`provider-turn:${key}`);
    const nestedId = NodeId.make(`node:${key}:nested`);
    const grandchildRootId = NodeId.make(`node:${key}:grandchild-root`);
    const finalized = yield* Deferred.make<ReadonlyArray<OrchestrationV2DomainEvent>>();
    const layerTest = RunExecutionService.layer.pipe(
      Layer.provide(
        Layer.mergeAll(
          RemoteReportInbox.layerEmpty,
          McpAppModelContext.layerEmpty,
          PreviewAgentActivity.layer,
          Layer.mock(CheckpointService.CheckpointServiceV2)({ captureBaseline: () => Effect.void }),
          layerTurnItemPositionsTest,
          mockEventSink({
            write: () => Effect.succeed([]),
            writeWithEffects: (input) =>
              Effect.as(
                input.events.some((event) => event.type === "run.updated")
                  ? Deferred.succeed(finalized, input.events)
                  : Effect.void,
                [],
              ),
          }),
          Layer.merge(IdAllocator.layer, ThreadCommandExecutor.layer),
          Layer.mock(ProviderEventIngestor.ProviderEventIngestorV2)({
            ingestNormalized: () => Effect.succeed([]),
          }),
          ServerSettings.layerTest(),
        ),
      ),
    );
    const subagentThread = (id: ThreadId, parentThreadId: ThreadId) =>
      ({
        type: "app_thread.created",
        driver,
        appThread: {
          id,
          lineage: { parentThreadId, relationshipToParent: "subagent", rootThreadId: threadId },
        },
      }) as ProviderAdapter.ProviderAdapterV2Event;
    const events: ReadonlyArray<ProviderAdapter.ProviderAdapterV2Event> = [
      subagentThread(childThreadId, threadId),
      subagentThread(grandchildThreadId, childThreadId),
      {
        type: "subagent.updated",
        driver,
        subagent: {
          id: nestedId,
          threadId: childThreadId,
          runId: null,
          origin: "provider_native",
          childThreadId: grandchildThreadId,
          status: "running",
        },
      } as ProviderAdapter.ProviderAdapterV2Event,
      {
        type: "node.updated",
        driver,
        node: {
          id: grandchildRootId,
          threadId: grandchildThreadId,
          runId: null,
          kind: "root_turn",
          status: "running",
        },
      } as ProviderAdapter.ProviderAdapterV2Event,
      {
        type: "turn.terminal",
        driver,
        providerThreadId,
        providerTurnId: rootProviderTurnId,
        runOrdinal: 1,
        status: "interrupted",
        failure: null,
        threadDisposition: "reusable",
      },
    ];

    yield* Effect.gen(function* () {
      const runExecution = yield* RunExecutionService.RunExecutionServiceV2;
      yield* runExecution.startRootRun({
        commandId: CommandId.make(`command:${key}`),
        appThread: rootAppThread(threadId),
        providerSessionId: ProviderSessionId.make(`session:${key}`),
        session: {
          events: Stream.fromIterable(events),
          startTurn: () => Effect.void,
        } as unknown as ProviderAdapter.ProviderAdapterV2SessionRuntime,
        run: { id: runId, threadId, ordinal: 1, providerInstanceId } as OrchestrationV2Run,
        rootNode: { id: NodeId.make(`node:${key}`) } as OrchestrationV2ExecutionNode,
        checkpointScope: {
          id: CheckpointScopeId.make(`checkpoint-scope:${key}`),
        } as OrchestrationV2CheckpointScope,
        providerThread: { id: providerThreadId, driver } as OrchestrationV2ProviderThread,
        attempt: { id: attemptId, providerTurnId: rootProviderTurnId } as OrchestrationV2RunAttempt,
        attemptId,
        providerTurnOrdinal: 1,
        message: {
          messageId: MessageId.make(`message:${key}:user`),
          text: "Spawn a nested subagent.",
          attachments: [],
          createdBy: "user",
          creationSource: "web",
        },
        modelSelection: { instanceId: providerInstanceId, model: "gpt-5.4" },
        runtimePolicy: {
          runtimeMode: "full-access",
          interactionMode: "default",
          cwd: process.cwd(),
          approvalPolicy: "never",
          sandboxPolicy: { type: "readOnly", access: { type: "fullAccess" }, networkAccess: false },
        },
      });
    }).pipe(Effect.provide(layerTest));

    const ended = (yield* Deferred.await(finalized)).flatMap((event) =>
      event.type === "subagent.updated" || event.type === "node.updated"
        ? [[event.type, event.payload.id, event.payload.status]]
        : [],
    );
    assert.deepInclude(ended, ["subagent.updated", nestedId, "interrupted"]);
    assert.deepInclude(ended, ["node.updated", grandchildRootId, "interrupted"]);
  }),
);

it.effect("drains queued child output after the root loses provider-thread ownership", () =>
  Effect.gen(function* () {
    const childEvents: Array<string> = [];
    yield* runBackgroundItemScenario(
      "queued-child-output",
      (ids) => {
        const childProviderThreadId = ProviderThreadId.make(
          "provider-thread:queued-child-output:child",
        );
        const snapshot = (child: boolean, pendingBackgroundWork: boolean) => ({
          type: "provider_thread.updated" as const,
          driver,
          providerThread: {
            id: child ? childProviderThreadId : ids.providerThreadId,
            driver,
            providerInstanceId: ProviderInstanceId.make("codex"),
            providerSessionId: null,
            appThreadId: child ? ids.childThreadId : ids.threadId,
            ownerNodeId: null,
            nativeThreadRef: null,
            nativeConversationHeadRef: null,
            status: "idle",
            firstRunOrdinal: 1,
            lastRunOrdinal: 1,
            handoffIds: [],
            forkedFrom: null,
            pendingBackgroundTasks: [],
            createdAt: DateTime.makeUnsafe(0),
            updatedAt: DateTime.makeUnsafe(0),
          } satisfies OrchestrationV2ProviderThread,
          pendingBackgroundWork,
        });
        const childTurn = (status: "running" | "completed") => ({
          type: "provider_turn.updated" as const,
          driver,
          threadId: ids.childThreadId,
          providerTurn: {
            id: ProviderTurnId.make("provider-turn:queued-child-output:child"),
            providerThreadId: childProviderThreadId,
            runAttemptId: null,
            ordinal: 2,
            status,
          } as OrchestrationV2ProviderTurn,
        });
        const message = (text: string) =>
          ({
            type: "message.updated",
            driver,
            message: { threadId: ids.childThreadId, runId: null, text },
          }) as ProviderAdapter.ProviderAdapterV2Event;
        return [
          childThreadCreatedEvent(ids),
          snapshot(false, true),
          snapshot(true, true),
          subagentEvent(ids, "running"),
          rootTerminalEvent(ids, "completed"),
          snapshot(false, true),
          subagentEvent(ids, "completed"),
          childTurn("running"),
          message("GRANDCHILD_OK"),
          childTurn("completed"),
          snapshot(true, false),
          snapshot(false, false),
          message("after-drain"),
        ];
      },
      {
        keepEventStreamOpen: true,
        hasPendingBackgroundWorkForThread: () => Effect.succeed(false),
        providerThreadOwnerLost: true,
        onIngest: (event) =>
          Effect.sync(() => {
            if (event.type === "provider_turn.updated") {
              childEvents.push(event.providerTurn.status);
            }
            if (event.type === "message.updated") childEvents.push(event.message.text);
          }),
      },
    );
    assert.deepEqual(childEvents, ["running", "GRANDCHILD_OK", "completed"]);
  }),
);

it.effect("expires a stale child work snapshot after root ownership is lost", () =>
  Effect.gen(function* () {
    const consumed = yield* Deferred.make<void>();
    const snapshot = (
      id: ProviderThreadId,
      appThreadId: ThreadId,
      pendingBackgroundWork: boolean,
    ) => ({
      type: "provider_thread.updated" as const,
      driver,
      providerThread: { id, appThreadId, status: "idle" } as OrchestrationV2ProviderThread,
      pendingBackgroundWork,
    });
    const scenario = yield* runBackgroundItemScenario(
      "stale-child-snapshot",
      (ids) => [
        childThreadCreatedEvent(ids),
        snapshot(ProviderThreadId.make("provider-thread:stale-child"), ids.childThreadId, true),
        rootTerminalEvent(ids, "completed"),
        snapshot(ids.providerThreadId, ids.threadId, false),
      ],
      {
        keepEventStreamOpen: true,
        providerThreadOwnerLost: true,
        onEventsConsumed: Deferred.succeed(consumed, undefined).pipe(Effect.asVoid),
        closeDeadline: "10 seconds",
      },
    ).pipe(Effect.forkChild);
    yield* Deferred.await(consumed);
    yield* TestClock.adjust("4 seconds");
    assert.isUndefined(scenario.pollUnsafe(), "give pending native output time to arrive");
    yield* TestClock.adjust("6 seconds");
    yield* Fiber.join(scenario);
  }),
);

it.effect("keeps ingesting until queued background work clears after the probe goes idle", () =>
  Effect.gen(function* () {
    // The adapter's probe runs ahead of its event queue, so only the queued update may release.
    // A child transferred to another run takes its pending work with it.
    const pending = yield* Ref.make(true);
    const consumed = yield* Deferred.make<void>();
    const result = yield* Effect.raceFirst(
      runBackgroundItemScenario(
        "queued-background-work",
        (ids) => {
          const childProviderThreadId = ProviderThreadId.make(`${ids.providerThreadId}:child`);
          const childProviderTurnId = ProviderTurnId.make(`${ids.rootProviderTurnId}:child`);
          const running = subagentEvent(ids, "running");
          if (running.type !== "subagent.updated") throw new Error("Missing subagent");
          const linked = {
            ...running,
            subagent: {
              ...running.subagent,
              origin: "provider_native" as const,
              childThreadId: ids.childThreadId,
              providerThreadId: childProviderThreadId,
            },
          };
          const backgroundWork = (providerTurnId: ProviderTurnId, pending: boolean) =>
            ({
              type: "background_work.updated",
              driver,
              providerTurnId,
              pending,
            }) satisfies ProviderAdapter.ProviderAdapterV2Event;
          return [
            childThreadCreatedEvent(ids),
            linked,
            {
              type: "provider_turn.updated",
              driver,
              threadId: ids.childThreadId,
              providerTurn: {
                id: childProviderTurnId,
                providerThreadId: childProviderThreadId,
                runAttemptId: null,
                status: "completed",
              },
            } as ProviderAdapter.ProviderAdapterV2Event,
            backgroundWork(childProviderTurnId, true),
            backgroundWork(ids.rootProviderTurnId, true),
            rootTerminalEvent(ids, "completed"),
            { ...linked, subagent: { ...linked.subagent, runId: RunId.make("run:replacement") } },
            backgroundTurnItemEvent(ids, "dynamic_tool", "completed", 1),
            backgroundWork(ids.rootProviderTurnId, false),
          ];
        },
        {
          keepEventStreamOpen: true,
          hasPendingBackgroundWorkForThread: () => Ref.get(pending),
          onFinalized: () => Ref.set(pending, false),
          onEventsConsumed: Deferred.succeed(consumed, undefined).pipe(Effect.asVoid),
        },
      ).pipe(Effect.asSome),
      Deferred.await(consumed).pipe(Effect.as(Option.none())),
    );
    assert.deepEqual(
      result,
      Option.some(["subagent:running", "root-finalized", "turn_item:completed"]),
    );
  }),
);

it.effect("keeps ingesting a child thread's late background item completion", () =>
  Effect.gen(function* () {
    const observed = yield* runBackgroundItemScenario("bg-child-item", (ids) => [
      childThreadCreatedEvent(ids),
      subagentEvent(ids, "running"),
      childBackgroundTurnItemEvent(ids, "running", 1),
      rootTerminalEvent(ids, "completed"),
      subagentEvent(ids, "completed"),
      childBackgroundTurnItemEvent(ids, "completed", 2),
    ]);
    assert.deepEqual(observed, [
      "subagent:running",
      "turn_item:running",
      "root-finalized",
      "subagent:completed",
      "turn_item:completed",
    ]);
  }),
);

it.effect.each([null, "run:nested-sdk"] as const)(
  "releases a settled run when its live child transfers to another run (%s)",
  (nestedRunId) =>
    Effect.gen(function* () {
      const consumed = yield* Deferred.make<void>();
      const result = yield* Effect.raceFirst(
        runBackgroundItemScenario(
          "child-transfer-release",
          (ids) => {
            const running = subagentEvent(ids, "running");
            if (running.type !== "subagent.updated") throw new Error("Missing subagent");
            const linked = {
              ...running,
              subagent: {
                ...running.subagent,
                origin: "provider_native" as const,
                childThreadId: ids.childThreadId,
                providerThreadId: null,
              },
            };
            return [
              childThreadCreatedEvent(ids),
              linked,
              {
                ...linked,
                subagent: {
                  ...linked.subagent,
                  id: NodeId.make("node:child-transfer-release:nested"),
                  threadId: ids.childThreadId,
                  runId: nestedRunId === null ? null : RunId.make(nestedRunId),
                  childThreadId: null,
                },
              },
              childBackgroundTurnItemEvent(ids, "running", 1),
              rootTerminalEvent(ids, "completed"),
              { ...linked, subagent: { ...linked.subagent, runId: RunId.make("run:replacement") } },
            ];
          },
          {
            keepEventStreamOpen: true,
            onEventsConsumed: Deferred.succeed(consumed, undefined).pipe(Effect.asVoid),
          },
        ).pipe(Effect.asSome),
        Deferred.await(consumed).pipe(Effect.as(Option.none())),
      );
      assert.isTrue(
        Option.isSome(result),
        "the transferred child must release its prior subscription",
      );
      if (Option.isSome(result))
        assert.deepEqual(result.value, [
          "subagent:running",
          "subagent:running",
          "turn_item:running",
          "root-finalized",
        ]);
    }),
);

it.effect.each(["none", "sibling", "grandchild"] as const)(
  "drops a transferred child's pending snapshot but keeps other owned pending work (%s)",
  (otherPending) =>
    Effect.gen(function* () {
      const consumed = yield* Deferred.make<void>();
      const result = yield* Effect.raceFirst(
        runBackgroundItemScenario(
          "child-transfer-pending",
          (ids) => {
            const childProviderThreadId = ProviderThreadId.make(
              "provider-thread:child-transfer-pending:child",
            );
            const otherThreadId = ThreadId.make("thread:child-transfer-pending:other");
            const snapshot = (
              providerThreadId: ProviderThreadId,
              appThreadId: ThreadId,
              pendingBackgroundWork: boolean,
            ) => ({
              type: "provider_thread.updated" as const,
              driver,
              providerThread: {
                id: providerThreadId,
                appThreadId,
                status: "idle",
              } as OrchestrationV2ProviderThread,
              pendingBackgroundWork,
            });
            const running = subagentEvent(ids, "running");
            if (running.type !== "subagent.updated") throw new Error("Missing subagent");
            const linked = {
              ...running,
              subagent: {
                ...running.subagent,
                origin: "provider_native" as const,
                childThreadId: ids.childThreadId,
                providerThreadId: childProviderThreadId,
              },
            };
            // A grandchild stays with this run when its parent moves; a sibling was never the child's.
            const other =
              otherPending === "none"
                ? []
                : [
                    {
                      ...childThreadCreatedEvent(ids),
                      appThread: {
                        id: otherThreadId,
                        lineage: {
                          parentThreadId:
                            otherPending === "grandchild" ? ids.childThreadId : ids.threadId,
                          relationshipToParent: "subagent",
                          rootThreadId: ids.threadId,
                        },
                      },
                    } as ProviderAdapter.ProviderAdapterV2Event,
                    snapshot(
                      ProviderThreadId.make("provider-thread:child-transfer-pending:other"),
                      otherThreadId,
                      true,
                    ),
                  ];
            return [
              childThreadCreatedEvent(ids),
              linked,
              snapshot(childProviderThreadId, ids.childThreadId, true),
              ...other,
              rootTerminalEvent(ids, "completed"),
              { ...linked, subagent: { ...linked.subagent, runId: RunId.make("run:replacement") } },
              snapshot(childProviderThreadId, ids.childThreadId, false),
            ];
          },
          {
            keepEventStreamOpen: true,
            hasPendingBackgroundWorkForThread: () => Effect.succeed(false),
            onEventsConsumed: Deferred.succeed(consumed, undefined).pipe(Effect.asVoid),
          },
        ).pipe(Effect.asSome),
        Deferred.await(consumed).pipe(Effect.as(Option.none())),
      );
      assert.strictEqual(
        Option.isSome(result),
        otherPending === "none",
        "only pending work this run still owns may keep the prior subscription open",
      );
    }),
);

// The handover event is not this run's, yet it is what settles the run's agent turns.
it.effect(
  "ends preview activity when a transferred child settles a run kept open by background work",
  () =>
    Effect.gen(function* () {
      const active = yield* Deferred.make<boolean>();
      yield* runBackgroundItemScenario(
        "child-transfer-preview",
        (ids) => {
          const running = subagentEvent(ids, "running");
          if (running.type !== "subagent.updated") throw new Error("Missing subagent");
          const linked = {
            ...running,
            subagent: {
              ...running.subagent,
              origin: "provider_native" as const,
              childThreadId: ids.childThreadId,
              providerThreadId: null,
            },
          };
          return [
            childThreadCreatedEvent(ids),
            linked,
            backgroundTurnItemEvent(ids, "command_execution", "running", 1),
            rootTerminalEvent(ids, "completed"),
            { ...linked, subagent: { ...linked.subagent, runId: RunId.make("run:replacement") } },
          ];
        },
        {
          keepEventStreamOpen: true,
          afterEvents: (activity) =>
            activity
              .active(backgroundScenarioIds("child-transfer-preview").threadId)
              .pipe(Effect.flatMap((value) => Deferred.succeed(active, value))),
        },
      ).pipe(Effect.forkScoped);
      assert.isFalse(yield* Deferred.await(active));
    }).pipe(Effect.scoped),
);

it.effect("keeps ingesting a failed root's background item when its work continues", () =>
  Effect.gen(function* () {
    const observed = yield* runBackgroundItemScenario("bg-failed-continues", (ids) => [
      backgroundTurnItemEvent(ids, "command_execution", "running", 1),
      { ...rootTerminalEvent(ids, "failed"), childTurnsContinue: true },
      backgroundTurnItemEvent(ids, "command_execution", "completed", 2),
    ]);
    assert.deepEqual(observed, ["turn_item:running", "root-finalized", "turn_item:completed"]);
  }),
);

it.effect("does not pin ingestion on background items when the root turn is interrupted", () =>
  Effect.gen(function* () {
    const observed = yield* runBackgroundItemScenario("bg-interrupted", (ids) => [
      backgroundTurnItemEvent(ids, "command_execution", "running", 1),
      rootTerminalEvent(ids, "interrupted"),
      backgroundTurnItemEvent(ids, "command_execution", "completed", 2),
    ]);
    assert.deepEqual(observed, ["turn_item:running", "root-finalized"]);
  }),
);

it.effect("seeds inherited background items before their next update", () =>
  Effect.gen(function* () {
    const key = "inherited-background-seeded";
    const priorRunId = RunId.make(`run:${key}:prior`);
    const observed = yield* runBackgroundItemScenario(
      key,
      (ids) => [
        rootTerminalEvent(ids, "completed"),
        backgroundTurnItemEventForRun(ids, priorRunId, "subagent", "completed", 1),
      ],
      {
        loadInheritedBackgroundTurnItems: () =>
          Effect.succeed([{ id: TurnItemId.make(`turn-item:${key}`), runId: priorRunId }]),
      },
    );

    assert.deepEqual(observed, ["root-finalized", "turn_item:completed"]);
  }),
);

it.effect("refreshes inherited background items after event subscription", () =>
  Effect.gen(function* () {
    const key = "inherited-background-subscription-refresh";
    const ids = backgroundScenarioIds(key);
    const priorRunId = RunId.make(`run:${key}:prior`);
    const itemStatus = yield* Ref.make<OrchestrationV2TurnItem["status"]>("running");
    const loadInheritedBackgroundTurnItems = () =>
      Ref.get(itemStatus).pipe(
        Effect.map((status) =>
          RunExecutionService.selectInheritedBackgroundTurnItems({
            threadId: ids.threadId,
            currentProviderThreadId: ids.providerThreadId,
            currentRunOrdinal: 2,
            runs: [
              {
                id: priorRunId,
                threadId: ids.threadId,
                ordinal: 1,
                status: "interrupted",
              } as OrchestrationV2Run,
            ],
            turnItems: [
              {
                id: ids.itemId,
                threadId: ids.threadId,
                runId: priorRunId,
                providerThreadId: ids.providerThreadId,
                type: "subagent",
                status,
              } as OrchestrationV2TurnItem,
            ],
          }),
        ),
      );

    const observed = yield* runBackgroundItemScenario(
      key,
      (scenarioIds) => [rootTerminalEvent(scenarioIds, "completed")],
      {
        keepEventStreamOpen: true,
        loadInheritedBackgroundTurnItems,
        onSubscribe: Ref.set(itemStatus, "completed"),
      },
    );

    assert.deepEqual(yield* loadInheritedBackgroundTurnItems(), []);
    assert.deepEqual(observed, ["root-finalized"]);
  }),
);

it.effect(
  "cascade-terminalizes run-owned subagent rows on interrupt before root finalization",
  () =>
    Effect.gen(function* () {
      const ids = backgroundScenarioIds("subagent-interrupt-cascade");
      const childThreadId = ids.childThreadId;
      const unrelatedChildThreadId = ThreadId.make(
        "thread:subagent-interrupt-cascade:unrelated-child",
      );
      const providerInstanceId = ProviderInstanceId.make("codex");
      const written = yield* Ref.make<ReadonlyArray<OrchestrationV2DomainEvent>>([]);
      const ingested = yield* Ref.make<ReadonlyArray<ProviderAdapter.ProviderAdapterV2Event>>([]);
      const ingestionDone = yield* Deferred.make<void>();
      const layerTest = RunExecutionService.layer.pipe(
        Layer.provide(
          Layer.mergeAll(
            McpAppModelContext.layerEmpty,
            RemoteReportInbox.layerEmpty,
            PreviewAgentActivity.layer,
            Layer.mock(CheckpointService.CheckpointServiceV2)({
              captureBaseline: () => Effect.void,
            }),
            layerTurnItemPositionsTest,
            mockEventSink({
              write: () => Effect.succeed([]),
              writeWithEffects: (input) =>
                Effect.gen(function* () {
                  yield* Ref.update(written, (current) => [...current, ...input.events]);
                  return [];
                }),
              writeIfRunCurrent: () => Effect.succeed({ committed: true, storedEvents: [] }),
            }),
            Layer.merge(IdAllocator.layer, ThreadCommandExecutor.layer),
            Layer.mock(ProviderEventIngestor.ProviderEventIngestorV2)({
              ingestNormalized: (input) =>
                Ref.update(ingested, (current) => [...current, input.event]).pipe(Effect.as([])),
            }),
            ServerSettings.layerTest(),
          ),
        ),
      );

      const runningSubagent = makeRunOwnedSubagentFixture({
        ids,
        providerInstanceId,
        childThreadId,
        driver,
        status: "running",
      });
      const runningTurnItem = makeRunOwnedSubagentTurnItemFixture({
        ids,
        providerInstanceId,
        childThreadId,
        driver,
        status: "running",
      });
      const runningNode = makeRunOwnedSubagentNodeFixture({
        ids,
        status: "running",
      });
      const runningChildNode = makeRunOwnedSubagentChildNodeFixture({
        ids,
        status: "running",
      });
      const memberThreadId = ThreadId.make("thread:subagent-interrupt-cascade:member");
      const runningMember = {
        ...runningSubagent,
        id: NodeId.make("node:subagent-interrupt-cascade:member"),
        threadId: childThreadId,
        runId: null,
        parentNodeId: runningChildNode.id,
        childThreadId: memberThreadId,
      };
      const foreignSubagent = {
        ...runningMember,
        id: NodeId.make("node:subagent-interrupt-cascade:foreign-subagent"),
        runId: RunId.make("run:subagent-interrupt-cascade:foreign"),
        childThreadId: unrelatedChildThreadId,
      };
      const runningMemberRoot = {
        ...runningChildNode,
        id: NodeId.make("node:subagent-interrupt-cascade:member-root"),
        threadId: memberThreadId,
        rootNodeId: NodeId.make("node:subagent-interrupt-cascade:member-root"),
      };
      const foreignChildNode = {
        ...runningChildNode,
        id: NodeId.make("node:subagent-interrupt-cascade:foreign-child"),
        runId: foreignSubagent.runId,
      };
      const runningChildTurnItem = makeLinkedChildTurnItemFixture({
        ids,
        driver,
        type: "command_execution",
      });
      const foreignChildTurnItem = {
        ...runningChildTurnItem,
        id: TurnItemId.make("turn-item:subagent-interrupt-cascade:foreign-child"),
        runId: foreignSubagent.runId,
      };
      const suppressedChildAssistantTurnItem = makeLinkedChildTurnItemFixture({
        ids: {
          ...ids,
          childItemId: TurnItemId.make("turn-item:subagent-interrupt-cascade:suppressed-assistant"),
        },
        driver,
        type: "assistant_message",
      });
      const unrelatedChildNode = {
        ...runningChildNode,
        id: NodeId.make("node:subagent-interrupt-cascade:unrelated-child"),
        threadId: unrelatedChildThreadId,
        runId: ids.runId,
        rootNodeId: NodeId.make("node:subagent-interrupt-cascade:unrelated-child"),
      };
      const unrelatedChildTurnItem = {
        ...runningChildTurnItem,
        id: TurnItemId.make("turn-item:subagent-interrupt-cascade:unrelated-child"),
        threadId: unrelatedChildThreadId,
        nodeId: unrelatedChildNode.id,
      };

      yield* Effect.gen(function* () {
        const runExecution = yield* RunExecutionService.RunExecutionServiceV2;
        yield* runExecution.startRootRun({
          commandId: CommandId.make("command:subagent-interrupt-cascade"),
          appThread: rootAppThread(ids.threadId),
          providerSessionId: ProviderSessionId.make("session:subagent-interrupt-cascade"),
          session: {
            events: Stream.empty,
            subscribeEvents: Effect.succeed({
              events: Stream.fromIterable([
                childThreadCreatedEvent(ids),
                {
                  type: "subagent.updated",
                  driver,
                  subagent: runningSubagent,
                },
                {
                  type: "node.updated",
                  driver,
                  node: runningNode,
                },
                {
                  type: "node.updated",
                  driver,
                  node: runningChildNode,
                },
                {
                  type: "node.updated",
                  driver,
                  node: unrelatedChildNode,
                },
                {
                  type: "turn_item.updated",
                  driver,
                  turnItem: runningTurnItem,
                },
                {
                  type: "turn_item.updated",
                  driver,
                  turnItem: runningChildTurnItem,
                },
                {
                  type: "turn_item.updated",
                  driver,
                  turnItem: suppressedChildAssistantTurnItem,
                },
                {
                  type: "turn_item.updated",
                  driver,
                  turnItem: unrelatedChildTurnItem,
                },
                { type: "subagent.updated", driver, subagent: runningMember },
                { type: "subagent.updated", driver, subagent: foreignSubagent },
                { type: "node.updated", driver, node: runningMemberRoot },
                { type: "node.updated", driver, node: foreignChildNode },
                { type: "turn_item.updated", driver, turnItem: foreignChildTurnItem },
                rootTerminalEvent(ids, "interrupted"),
                {
                  type: "subagent.updated",
                  driver,
                  subagent: {
                    ...runningSubagent,
                    status: "completed" as const,
                    result: "should-not-apply",
                    completedAt: runningSubagent.updatedAt,
                  },
                },
                {
                  type: "turn_item.updated",
                  driver,
                  turnItem: {
                    ...runningTurnItem,
                    status: "completed" as const,
                    result: "should-not-apply",
                    completedAt: runningTurnItem.updatedAt,
                    updatedAt: runningTurnItem.updatedAt,
                  },
                },
                {
                  type: "turn_item.updated",
                  driver,
                  turnItem: {
                    ...runningChildTurnItem,
                    status: "completed" as const,
                    completedAt: runningChildTurnItem.updatedAt,
                    updatedAt: runningChildTurnItem.updatedAt,
                  },
                },
                {
                  type: "node.updated",
                  driver,
                  node: {
                    ...runningChildNode,
                    status: "completed" as const,
                    completedAt: runningChildNode.startedAt,
                  },
                },
              ] satisfies ReadonlyArray<ProviderAdapter.ProviderAdapterV2Event>),
              close: Deferred.succeed(ingestionDone, undefined),
            }),
            startTurn: () => Effect.void,
          } as unknown as ProviderAdapter.ProviderAdapterV2SessionRuntime,
          run: {
            id: ids.runId,
            threadId: ids.threadId,
            ordinal: 1,
            providerInstanceId,
          } as OrchestrationV2Run,
          rootNode: { id: ids.rootNodeId } as OrchestrationV2ExecutionNode,
          checkpointScope: {
            id: CheckpointScopeId.make("checkpoint-scope:subagent-interrupt-cascade"),
          } as OrchestrationV2CheckpointScope,
          providerThread: {
            id: ids.providerThreadId,
            driver,
          } as OrchestrationV2ProviderThread,
          attempt: {
            id: ids.attemptId,
            providerTurnId: ids.rootProviderTurnId,
          } as OrchestrationV2RunAttempt,
          attemptId: ids.attemptId,
          relatedThreadIds: [unrelatedChildThreadId, memberThreadId],
          providerTurnOrdinal: 1,
          message: {
            messageId: MessageId.make("message:subagent-interrupt-cascade:user"),
            text: "Spawn a subagent then stop.",
            attachments: [],
            createdBy: "user",
            creationSource: "web",
          },
          modelSelection: { instanceId: providerInstanceId, model: "gpt-5.4" },
          runtimePolicy: {
            runtimeMode: "full-access",
            interactionMode: "default",
            cwd: process.cwd(),
            approvalPolicy: "never",
            sandboxPolicy: {
              type: "readOnly",
              access: { type: "fullAccess" },
              networkAccess: false,
            },
          },
        });
      }).pipe(Effect.provide(layerTest));

      const closed = yield* Deferred.await(ingestionDone).pipe(Effect.timeoutOption("2 seconds"));
      assert.isTrue(Option.isSome(closed), "event ingestion fiber did not finish");

      const events = yield* Ref.get(written);
      const subagentEvents = events.flatMap((event) =>
        event.type === "subagent.updated" ? [event] : [],
      );
      const turnItemEvents = events.flatMap((event) => {
        if (event.type !== "turn-item.updated" || event.payload.type !== "subagent") {
          return [];
        }
        return [
          {
            ...event,
            payload: event.payload,
          },
        ];
      });
      const nodeEvents = events.flatMap((event) =>
        event.type === "node.updated" &&
        event.payload.status === "interrupted" &&
        (event.payload.id === runningNode.id || event.payload.id === runningChildNode.id)
          ? [event]
          : [],
      );
      const runUpdatedIndex = events.findIndex((event) => event.type === "run.updated");
      assert.isAtLeast(runUpdatedIndex, 0, "root run.updated must be written");

      assert.lengthOf(subagentEvents, 2);
      const terminalSubagent = subagentEvents.find(
        (event) => event.payload.id === runningSubagent.id,
      );
      const terminalMember = subagentEvents.find((event) => event.payload.id === runningMember.id);
      assert.isDefined(terminalMember);
      assert.equal(terminalMember.payload.status, "interrupted");
      assert.equal(terminalMember.payload.runId, null);
      assert.equal(terminalMember.payload.childThreadId, memberThreadId);
      assert.isTrue(
        events.some(
          (event) =>
            event.type === "node.updated" &&
            event.payload.id === runningMemberRoot.id &&
            event.payload.status === "interrupted",
        ),
      );
      assert.isFalse(
        events.some(
          (event) => event.type === "subagent.updated" && event.payload.id === foreignSubagent.id,
        ),
      );
      assert.isFalse(
        events.some(
          (event) => event.type === "node.updated" && event.payload.id === foreignChildNode.id,
        ),
      );
      assert.isFalse(
        events.some(
          (event) =>
            event.type === "turn-item.updated" && event.payload.id === foreignChildTurnItem.id,
        ),
      );
      assert.isDefined(terminalSubagent);
      assert.equal(terminalSubagent.payload.status, "interrupted");
      assert.equal(terminalSubagent.payload.childThreadId, childThreadId);
      assert.equal(terminalSubagent.payload.result, null);
      assert.isNotNull(terminalSubagent.payload.completedAt);

      assert.lengthOf(turnItemEvents, 1);
      const terminalTurnItem = turnItemEvents[0];
      assert.isDefined(terminalTurnItem);
      assert.equal(terminalTurnItem.payload.status, "interrupted");
      assert.equal(terminalTurnItem.payload.childThreadId, childThreadId);
      assert.equal(terminalTurnItem.payload.result, null);

      const terminalChildTurnItems = events.flatMap((event) =>
        event.type === "turn-item.updated" &&
        event.payload.id === runningChildTurnItem.id &&
        event.payload.status === "interrupted"
          ? [event]
          : [],
      );
      assert.lengthOf(terminalChildTurnItems, 1);
      const terminalChildTurnItem = terminalChildTurnItems[0];
      assert.isDefined(terminalChildTurnItem);
      assert.equal(terminalChildTurnItem.threadId, childThreadId);
      assert.equal(terminalChildTurnItem.payload.threadId, childThreadId);
      assert.equal(terminalChildTurnItem.payload.runId, null);
      assert.equal(terminalChildTurnItem.payload.type, "command_execution");
      assert.isFalse(
        events.some(
          (event) =>
            event.type === "turn-item.updated" &&
            event.payload.id === unrelatedChildTurnItem.id &&
            event.payload.status === "interrupted",
        ),
        "related but unlinked child turn items must not cascade",
      );
      assert.isFalse(
        events.some(
          (event) =>
            event.type === "turn-item.updated" &&
            event.payload.id === suppressedChildAssistantTurnItem.id,
        ),
        "suppressed streaming child items must not be created by the cascade",
      );

      assert.lengthOf(nodeEvents, 2);
      assert.isTrue(
        nodeEvents.some(
          (event) => event.payload.id === runningNode.id && event.payload.kind === "subagent",
        ),
      );
      assert.isFalse(
        events.some(
          (event) =>
            event.type === "node.updated" &&
            event.payload.id === unrelatedChildNode.id &&
            event.payload.status === "interrupted",
        ),
        "owned child threads without a live run-owned subagent link must not cascade",
      );
      assert.isTrue(
        nodeEvents.some(
          (event) =>
            event.payload.id === runningChildNode.id &&
            event.runId === (runningChildNode.runId ?? ids.runId) &&
            event.payload.threadId === childThreadId &&
            event.payload.kind === "root_turn",
        ),
      );

      const cascadeIndexes = events.flatMap((event, index) => {
        if (event.type === "subagent.updated" && event.payload.status === "interrupted") {
          return [index];
        }
        if (
          event.type === "turn-item.updated" &&
          event.payload.status === "interrupted" &&
          (event.payload.type === "subagent" || event.payload.id === runningChildTurnItem.id)
        ) {
          return [index];
        }
        if (event.type === "node.updated" && event.payload.status === "interrupted") {
          return event.payload.id === runningNode.id || event.payload.id === runningChildNode.id
            ? [index]
            : [];
        }
        return [];
      });
      assert.isTrue(
        cascadeIndexes.every((index) => index < runUpdatedIndex),
        "subagent cascade must precede run.updated",
      );
      assert.isFalse(
        events.some((event) => {
          if (event.type === "subagent.updated") {
            return event.payload.status === "completed";
          }
          if (event.type === "turn-item.updated" && event.payload.type === "subagent") {
            return event.payload.status === "completed";
          }
          return false;
        }),
        "late provider completion must not reopen cascaded subagent rows",
      );
      assert.isFalse(
        (yield* Ref.get(ingested)).some(
          (event) =>
            (event.type === "subagent.updated" && event.subagent.status === "completed") ||
            (event.type === "turn_item.updated" && event.turnItem.status === "completed") ||
            (event.type === "node.updated" && event.node.status === "completed"),
        ),
        "late provider completion must not be ingested after interrupt",
      );
    }),
);

it.effect("fails the originating run when an asynchronous checkpoint fails", () =>
  Effect.gen(function* () {
    const started = yield* Deferred.make<void>();
    const stopped = yield* Deferred.make<void>();
    const now = yield* DateTime.now;
    const { finalEvents } = yield* captureRootRunTermination({
      key: "stream-checkpoint-failure",
      streamingCheckpoints: true,
      initialProviderTurnId: null,
      shouldFinalizeRun: () => Effect.succeed(true),
      startTurn: () =>
        Deferred.succeed(started, undefined).pipe(Effect.andThen(Deferred.await(stopped))),
      interruptTurn: () => Deferred.succeed(stopped, undefined).pipe(Effect.asVoid),
      events: (ids) =>
        Stream.unwrap(
          Deferred.await(started).pipe(
            Effect.as(
              Stream.make({
                type: "provider_turn.updated" as const,
                driver,
                providerTurn: {
                  id: ids.rootProviderTurnId,
                  providerThreadId: ids.providerThreadId,
                  nodeId: ids.rootNodeId,
                  runAttemptId: ids.attemptId,
                  nativeTurnRef: null,
                  ordinal: 1,
                  status: "running" as const,
                  startedAt: now,
                  completedAt: null,
                },
              }).pipe(Stream.concat(Stream.never)),
            ),
          ),
        ),
      ingestNormalized: (input) =>
        Effect.gen(function* () {
          const owner = yield* StreamingCheckpointCoordinator.StreamingCheckpointOwner;
          if (owner !== undefined)
            yield* Deferred.fail(
              owner,
              new ProviderEventIngestor.ProviderEventPublishError({
                providerSessionId: input.providerSessionId,
                eventCount: 1,
              }),
            );
          return [];
        }),
    });
    assert.isTrue(
      finalEvents.some(
        (event) => event.type === "run.updated" && event.payload.status === "failed",
      ),
    );
  }),
);

it.effect("omits interrupt results and subagent cascade for a superseded attempt", () =>
  Effect.gen(function* () {
    const { written, observed } = yield* captureRootRunTermination({
      key: "steer-supersede",
      shouldFinalizeRun: () => Effect.succeed(false),
      seedOpenSubagent: true,
    });
    assert.deepEqual(
      written.map((item) => item.type),
      [],
    );
    assert.deepEqual(observed, []);
  }),
);

it.effect("emits run_interrupt_result when superseded attempt still has a hard-stop request", () =>
  Effect.gen(function* () {
    const { written, observed } = yield* captureRootRunTermination({
      key: "stop-then-steer-supersede",
      shouldFinalizeRun: () => Effect.succeed(false),
      hasUnpairedRunInterruptRequest: () => Effect.succeed(true),
      loadRunInterruptReason: () => Effect.succeed("Stopped by an agent: replaced"),
    });
    assert.deepEqual(
      written.map((item) => [item.type, "message" in item ? item.message : undefined]),
      [["run_interrupt_result", "Stopped by an agent: replaced"]],
    );
    assert.deepEqual(observed, ["pull-requests-refreshed"]);
    const ids = backgroundScenarioIds("stop-then-steer-supersede");
    const expectedRequestId = yield* Effect.gen(function* () {
      const idAllocator = yield* IdAllocator.IdAllocatorV2;
      return idAllocator.derive.runSignalTurnItem({
        runId: ids.runId,
        signal: "interrupt-request",
      });
    }).pipe(Effect.provide(IdAllocator.layer));
    assert.equal(written[0]?.parentItemId, expectedRequestId);
  }),
);

it.effect("does not overwrite Stop when ownership changes after the finalization read", () =>
  Effect.gen(function* () {
    const { written, observed, submittedEffects, committedEffects } =
      yield* captureRootRunTermination({
        key: "stop-wins-finalization-gap",
        shouldFinalizeRun: () => Effect.succeed(true),
        rejectTerminalWrite: true,
      });
    assert.deepEqual(written, []);
    assert.deepEqual(observed, []);
    assert.deepEqual(
      submittedEffects.map((effect) => effect.request.type),
      ["checkpoint.capture"],
    );
    assert.deepEqual(committedEffects, []);
  }),
);

it.effect.each([
  { providerReason: undefined, requestReason: undefined, expected: "Stopped by the provider" },
  {
    providerReason: "preCompact hook (project): Save a checkpoint.",
    requestReason: undefined,
    expected: "preCompact hook (project): Save a checkpoint.",
  },
  {
    providerReason: "preCompact hook (project): Save a checkpoint.",
    requestReason: "Stopped by the user",
    expected: "Stopped by the user",
  },
])(
  "emits run_interrupt_result with $expected when finalizing the active attempt",
  ({ providerReason, requestReason, expected }) =>
    Effect.gen(function* () {
      const { written, observed, committedEffects } = yield* captureRootRunTermination({
        key: "hard-stop",
        shouldFinalizeRun: () => Effect.succeed(true),
        loadRunInterruptReason: () => Effect.succeed(requestReason),
        events: (ids) =>
          Stream.make({ ...rootTerminalEvent(ids, "interrupted"), reason: providerReason }),
      });
      assert.deepEqual(
        written.map((item) => item.type),
        ["run_interrupt_result"],
      );
      assert.deepEqual(observed, ["run:interrupted", "pull-requests-refreshed"]);
      assert.equal(
        written[0]?.type === "run_interrupt_result" ? written[0].message : undefined,
        expected,
      );
      assert.deepEqual(
        committedEffects.map((effect) => effect.request.type),
        ["checkpoint.capture"],
      );
    }),
);

it.effect("records a finished run as failed when its ownership check cannot be read", () =>
  Effect.gen(function* () {
    const { observed } = yield* captureRootRunTermination({
      key: "finalize-guard-read-failure",
      shouldFinalizeRun: () =>
        Effect.fail(
          new ProjectionStore.ProjectionStoreReadError({
            threadId: ThreadId.make("thread:finalize-guard-read-failure"),
            cause: "database unavailable",
          }),
        ),
      events: (ids) => Stream.make(rootTerminalEvent(ids, "completed")),
    });
    assert.include(observed, "run:failed");
  }),
);

it.effect("does not refresh pull requests for auxiliary or stale provider terminals", () =>
  Effect.gen(function* () {
    const { observed } = yield* captureRootRunTermination({
      key: "pull-request-refresh:auxiliary",
      shouldFinalizeRun: () => Effect.succeed(true),
      events: (ids) =>
        Stream.fromIterable([
          rootTerminalEvent(
            { ...ids, rootProviderTurnId: ProviderTurnId.make("turn:child") },
            "completed",
          ),
          rootTerminalEvent(
            { ...ids, rootProviderTurnId: ProviderTurnId.make("turn:previous") },
            "interrupted",
          ),
          rootTerminalEvent(ids, "cancelled"),
        ]),
    });
    assert.deepEqual(observed, ["run:cancelled", "pull-requests-refreshed"]);
  }),
);

it.effect("records a provider's input rejection at turn start in the terminal error", () =>
  Effect.gen(function* () {
    const rejection = "goal objective must be at most 4000 characters";
    const { written, observed } = yield* captureRootRunTermination({
      key: "start-failure:input-rejected",
      shouldFinalizeRun: () => Effect.succeed(true),
      events: () => Stream.never,
      afterStart: (closed) => Deferred.succeed(closed, undefined),
      startTurn: (turnInput) =>
        Effect.fail(
          new ProviderAdapter.ProviderAdapterTurnStartError({
            driver,
            threadId: turnInput.threadId,
            providerThreadId: turnInput.providerThread.id,
            runId: turnInput.runId,
            cause: new CodexAppServerRequestError({
              code: -32600,
              errorMessage: rejection,
              method: "thread/goal/set",
            }),
          }),
        ),
    });
    assert.deepEqual(observed, ["run:failed", "pull-requests-refreshed"]);
    const error = written.find((item) => item.type === "error");
    assert.include(error?.failure.message ?? "", rejection);
  }),
);

registerCompactUnsupportedCase(captureRootRunTermination);

it.effect.each(["failure", "defect", "interrupt-failure", "ownership-lost"] as const)(
  "stops the live provider and background work before settling an ingestion %s",
  (failureMode) =>
    Effect.gen(function* () {
      const started = yield* Deferred.make<void>();
      const stopped = yield* Deferred.make<void>();
      const backgroundWorkRunning = yield* Ref.make(true);
      const backgroundWorkAtFinalization = yield* Ref.make<boolean | null>(null);
      const now = yield* DateTime.now;
      const interrupts = yield* Ref.make<
        ReadonlyArray<ProviderAdapter.ProviderAdapterV2InterruptInput>
      >([]);
      const ids = backgroundScenarioIds(`ingestion:${failureMode}`);
      const { written, observed, finalEvents } = yield* captureRootRunTermination({
        key: `ingestion:${failureMode}`,
        initialProviderTurnId: null,
        rejectTerminalWrite: failureMode === "ownership-lost",
        shouldFinalizeRun: () => Effect.succeed(true),
        startTurn: () =>
          Deferred.succeed(started, undefined).pipe(Effect.andThen(Deferred.await(stopped))),
        events: () =>
          Stream.unwrap(
            Deferred.await(started).pipe(
              Effect.as(
                Stream.make({
                  type: "provider_turn.updated" as const,
                  driver,
                  providerTurn: {
                    id: ids.rootProviderTurnId,
                    providerThreadId: ids.providerThreadId,
                    nodeId: ids.rootNodeId,
                    runAttemptId: ids.attemptId,
                    nativeTurnRef: null,
                    ordinal: 1,
                    status: "running" as const,
                    startedAt: now,
                    completedAt: null,
                  },
                }),
              ),
            ),
          ),
        ingestNormalized: () => {
          const error = new ProviderEventIngestor.ProviderEventPublishError({
            providerSessionId: ProviderSessionId.make(`session:${failureMode}`),
            eventCount: 1,
            cause: toPersistenceSqlError("OrchestrationEventStore.appendAgentEvents:insert")(
              new SqlError({
                reason: classifySqliteError(
                  Object.assign(new Error("unable to open database file"), { errcode: 14 }),
                ),
              }),
            ),
          });
          return failureMode === "defect" ? Effect.die(error) : Effect.fail(error);
        },
        interruptTurn: (input) =>
          Ref.update(interrupts, (current) => [...current, input]).pipe(
            Effect.andThen(
              input.requestRuntimeRestart === true && failureMode !== "interrupt-failure"
                ? Ref.set(backgroundWorkRunning, false)
                : Effect.void,
            ),
            Effect.andThen(Deferred.succeed(stopped, undefined)),
            Effect.andThen(
              failureMode === "interrupt-failure"
                ? Effect.fail(
                    new ProviderAdapter.ProviderAdapterInterruptError({
                      driver,
                      providerThreadId: input.providerThread.id,
                      providerTurnId: input.providerTurnId,
                      cause: "provider already exited",
                    }),
                  )
                : Effect.void,
            ),
          ),
        beforeTerminalWrite: () =>
          Effect.gen(function* () {
            const calls = yield* Ref.get(interrupts);
            assert.equal(calls.length, 1);
            assert.equal(calls[0]?.providerTurnId, ids.rootProviderTurnId);
            assert.equal(calls[0]?.providerThread.id, ids.providerThreadId);
            yield* Ref.set(backgroundWorkAtFinalization, yield* Ref.get(backgroundWorkRunning));
            return true;
          }),
      });
      if (failureMode === "ownership-lost") {
        assert.deepEqual(finalEvents, []);
        assert.deepEqual(observed, []);
      } else {
        assert.equal(
          yield* Ref.get(backgroundWorkAtFinalization),
          failureMode === "interrupt-failure",
        );
        assert.deepEqual(observed, ["run:failed", "pull-requests-refreshed"]);
        const error = written.find((item) => item.type === "error");
        assert.include(error?.failure.message ?? "", "(SQLITE_CANTOPEN)");
        const repaired = finalEvents.find((event) => event.type === "provider-turn.updated");
        if (failureMode === "interrupt-failure") {
          assert.isUndefined(repaired);
        } else {
          assert.equal(repaired?.payload.id, ids.rootProviderTurnId);
          assert.equal(repaired?.payload.status, "interrupted");
          assert.isNotNull(repaired?.payload.completedAt);
        }
      }
    }),
);

it.effect.each([
  { status: "completed", failure: "later-stream", interrupt: "succeeds" },
  { status: "failed", failure: "later-stream", interrupt: "succeeds" },
  { status: "completed", failure: "terminal-ingest", interrupt: "succeeds" },
  { status: "completed", failure: "terminal-ingest", interrupt: "fails" },
] as const)(
  "stores a $status root provider turn snapshot after a $failure failure only if the interrupt succeeds (it $interrupt)",
  ({ status, failure, interrupt }) =>
    Effect.gen(function* () {
      const now = yield* DateTime.now;
      const terminalAt = DateTime.subtract(now, { seconds: 1 });
      const key = `terminal-snapshot:${status}:${failure}:${interrupt}`;
      const durableTurns = yield* Ref.make<
        ReadonlyMap<ProviderTurnId, OrchestrationV2ProviderTurn>
      >(new Map());
      const persist = (turn: OrchestrationV2ProviderTurn) =>
        Ref.update(durableTurns, (current) => new Map(current).set(turn.id, turn));
      const interrupts = yield* Ref.make<
        ReadonlyArray<ProviderAdapter.ProviderAdapterV2InterruptInput>
      >([]);
      const ids = backgroundScenarioIds(key);
      const rootTurn = (
        turnStatus: OrchestrationV2ProviderTurn["status"],
        completedAt: DateTime.Utc | null,
      ) => ({
        type: "provider_turn.updated" as const,
        driver,
        providerTurn: {
          id: ids.rootProviderTurnId,
          providerThreadId: ids.providerThreadId,
          nodeId: ids.rootNodeId,
          runAttemptId: ids.attemptId,
          nativeTurnRef: null,
          ordinal: 1,
          status: turnStatus,
          startedAt: terminalAt,
          completedAt,
        },
      });
      const { observed, finalEvents } = yield* captureRootRunTermination({
        key,
        shouldFinalizeRun: () => Effect.succeed(true),
        events: () =>
          Stream.make(rootTurn("running", null), rootTurn(status, terminalAt)).pipe(
            Stream.concat(
              failure === "later-stream"
                ? Stream.fail(
                    new ProviderAdapter.ProviderAdapterEventStreamError({
                      driver,
                      providerSessionId: ProviderSessionId.make(`session:${key}`),
                      cause: "provider process exited",
                    }),
                  )
                : Stream.empty,
            ),
          ),
        ingestNormalized: ({ event }) =>
          event.type !== "provider_turn.updated"
            ? Effect.succeed([])
            : failure === "terminal-ingest" && event.providerTurn.status !== "running"
              ? Effect.fail(
                  new ProviderEventIngestor.ProviderEventPublishError({
                    providerSessionId: ProviderSessionId.make(`session:${key}`),
                    eventCount: 1,
                    cause: new Error("SQLITE_FULL: database or disk is full"),
                  }),
                )
              : persist(event.providerTurn).pipe(Effect.as([])),
        interruptTurn: (input) =>
          Ref.update(interrupts, (current) => [...current, input]).pipe(
            Effect.andThen(
              interrupt === "fails"
                ? Effect.fail(
                    new ProviderAdapter.ProviderAdapterInterruptError({
                      driver,
                      providerThreadId: input.providerThread.id,
                      providerTurnId: input.providerTurnId,
                      cause: "provider already exited",
                    }),
                  )
                : Effect.void,
            ),
          ),
        beforeTerminalWrite: (request) =>
          Effect.forEach(request.events, (event) =>
            event.type === "provider-turn.updated" ? persist(event.payload) : Effect.void,
          ).pipe(Effect.as(true)),
      });
      const calls = yield* Ref.get(interrupts);
      assert.equal(calls.length, 1);
      assert.isTrue(calls[0]?.requestRuntimeRestart);
      assert.deepEqual(observed, ["run:failed", "pull-requests-refreshed"]);
      assert.isTrue(finalEvents.some((event) => event.type === "run.updated"));
      const durable = (yield* Ref.get(durableTurns)).get(ids.rootProviderTurnId);
      // A failed interrupt keeps the stored turn running for the next start to retry.
      assert.equal(durable?.status, interrupt === "fails" ? "running" : status);
      assert.deepEqual(durable?.completedAt, interrupt === "fails" ? null : terminalAt);
    }),
);

it.effect("does not interrupt an ended provider when its terminal write fails", () =>
  Effect.gen(function* () {
    const interrupts = yield* Ref.make(0);
    const writes = yield* Ref.make(0);
    const { observed } = yield* captureRootRunTermination({
      key: "terminal-write-failure",
      shouldFinalizeRun: () => Effect.succeed(true),
      events: (ids) => Stream.make(rootTerminalEvent(ids, "completed")),
      interruptTurn: () => Ref.update(interrupts, (count) => count + 1),
      beforeTerminalWrite: () =>
        Effect.gen(function* () {
          if ((yield* Ref.updateAndGet(writes, (count) => count + 1)) === 1) {
            return yield* new EventSink.EventSinkWriteError({ eventCount: 1 });
          }
          return true;
        }),
    });
    assert.equal(yield* Ref.get(interrupts), 0);
    assert.deepEqual(observed, ["run:failed", "pull-requests-refreshed"]);
  }),
);

it.effect("ends a running root command when the provider stream fails mid-turn", () =>
  Effect.gen(function* () {
    const now = yield* DateTime.now;
    const { written, observed } = yield* captureRootRunTermination({
      key: "stream-error-running-command",
      shouldFinalizeRun: () => Effect.succeed(true),
      events: (ids) =>
        Stream.make(
          {
            type: "provider_turn.updated" as const,
            driver,
            providerTurn: {
              id: ids.rootProviderTurnId,
              providerThreadId: ids.providerThreadId,
              nodeId: ids.rootNodeId,
              runAttemptId: ids.attemptId,
              nativeTurnRef: null,
              ordinal: 1,
              status: "running" as const,
              startedAt: now,
              completedAt: null,
            },
          },
          backgroundTurnItemEvent(ids, "command_execution", "running", 1),
        ).pipe(
          Stream.concat(
            Stream.fail(
              new ProviderAdapter.ProviderAdapterEventStreamError({
                driver,
                providerSessionId: ProviderSessionId.make("session:stream-error-running-command"),
                cause: "provider process exited",
              }),
            ),
          ),
        ),
      // The dead process cannot take the interrupt either.
      interruptTurn: (input) =>
        Effect.fail(
          new ProviderAdapter.ProviderAdapterInterruptError({
            driver,
            providerThreadId: input.providerThread.id,
            providerTurnId: input.providerTurnId,
            cause: "provider already exited",
          }),
        ),
    });
    assert.deepEqual(observed, ["run:failed", "pull-requests-refreshed"]);
    const ids = backgroundScenarioIds("stream-error-running-command");
    const endedCommand = written.find(
      (item) => item.id === ids.itemId && item.status !== "running",
    );
    assert.isDefined(endedCommand);
  }),
);

it.effect("fails the run when a released session's interrupt exits interrupted", () =>
  Effect.gen(function* () {
    const now = yield* DateTime.now;
    const key = "released-session-interrupted-interrupt";
    const { observed, finalEvents } = yield* captureRootRunTermination({
      key,
      shouldFinalizeRun: () => Effect.succeed(true),
      events: (ids) =>
        Stream.make({
          type: "provider_turn.updated" as const,
          driver,
          providerTurn: {
            id: ids.rootProviderTurnId,
            providerThreadId: ids.providerThreadId,
            nodeId: ids.rootNodeId,
            runAttemptId: ids.attemptId,
            nativeTurnRef: null,
            ordinal: 1,
            status: "running" as const,
            startedAt: now,
            completedAt: null,
          },
        }).pipe(
          Stream.concat(
            Stream.fail(
              new ProviderAdapter.ProviderAdapterEventStreamError({
                driver,
                providerSessionId: ProviderSessionId.make(`session:${key}`),
                raisedByGoat: true,
                cause: "Provider sign-in changed.",
              }),
            ),
          ),
        ),
      // An ACP session whose scope is already closing interrupts the join.
      interruptTurn: () => Effect.interrupt,
    });
    assert.deepEqual(observed, ["run:failed", "pull-requests-refreshed"]);
    assert.isTrue(finalEvents.some((event) => event.type === "run.updated"));
  }),
);

it.effect("keeps a running root command open when a write fails under a live provider", () =>
  Effect.gen(function* () {
    const key = "write-error-running-command";
    const ids = backgroundScenarioIds(key);
    const secondItemId = TurnItemId.make(`${ids.itemId}:second`);
    const { written, observed } = yield* captureRootRunTermination({
      key,
      shouldFinalizeRun: () => Effect.succeed(true),
      events: () =>
        Stream.make(
          backgroundTurnItemEvent(ids, "command_execution", "running", 1),
          backgroundTurnItemEvent(ids, "command_execution", "running", 2, secondItemId),
        ),
      ingestNormalized: ({ event }) =>
        event.type === "turn_item.updated" && event.turnItem.id === secondItemId
          ? Effect.fail(
              new ProviderEventIngestor.ProviderEventPublishError({
                providerSessionId: ProviderSessionId.make(`session:${key}`),
                eventCount: 1,
                cause: new Error("SQLITE_FULL: database or disk is full"),
              }),
            )
          : Effect.succeed([]),
    });
    assert.deepEqual(observed, ["run:failed", "pull-requests-refreshed"]);
    assert.isUndefined(written.find((item) => item.id === ids.itemId));
  }),
);

it.effect.each([
  { ended: true },
  // T3 ending the stream proves no dead runtime; Stop settles the work it releases.
  { ended: false, raisedByGoat: true },
  { ended: false, detachedThreadId: ThreadId.make("another-thread") },
  // A Stop that already settled the subagent keeps its result.
  { ended: false, stopped: true },
] as const)(
  "ends a subagent that outlived its root when the provider stream fails (%o)",
  ({ ended, raisedByGoat, detachedThreadId, stopped }) =>
    Effect.gen(function* () {
      const providerInstanceId = ProviderInstanceId.make("codex");
      const { finalEvents } = yield* captureRootRunTermination({
        key: "stream-error-outlived-subagent",
        shouldFinalizeRun: () => Effect.succeed(true),
        events: (ids) =>
          Stream.make(
            {
              type: "subagent.updated" as const,
              driver,
              subagent: makeRunOwnedSubagentFixture({
                ids,
                providerInstanceId,
                childThreadId: ids.childThreadId,
                driver,
                status: "running",
              }),
            },
            {
              type: "turn_item.updated" as const,
              driver,
              turnItem: makeRunOwnedSubagentTurnItemFixture({
                ids,
                providerInstanceId,
                childThreadId: ids.childThreadId,
                driver,
                status: "running",
              }),
            },
            rootTerminalEvent(ids, "completed"),
          ).pipe(
            Stream.concat(
              Stream.fail(
                new ProviderAdapter.ProviderAdapterEventStreamError({
                  driver,
                  providerSessionId: ProviderSessionId.make(
                    "session:stream-error-outlived-subagent",
                  ),
                  ...(raisedByGoat === undefined ? {} : { raisedByGoat }),
                  ...(detachedThreadId === undefined ? {} : { detachedThreadId }),
                  cause: "provider process exited",
                }),
              ),
            ),
          ),
        ...(stopped === true
          ? {
              settleStored: (work) => ({
                ...work,
                subagents: work.subagents.map((row) => ({ ...row, status: "interrupted" })),
                turnItems: work.turnItems.map((row) => ({ ...row, status: "interrupted" })),
              }),
            }
          : {}),
      });
      assert.deepEqual(
        finalEvents.flatMap((event) =>
          event.type === "run.updated" ||
          event.type === "subagent.updated" ||
          event.type === "turn-item.updated"
            ? [`${event.type}:${event.payload.status}`]
            : [],
        ),
        ended
          ? ["run.updated:waiting", "subagent.updated:failed", "turn-item.updated:failed"]
          : ["run.updated:waiting"],
      );
    }),
);

it.effect("does not treat malformed stream origin metadata as provider death", () =>
  Effect.gen(function* () {
    const key = "malformed-origin-running-command";
    const ids = backgroundScenarioIds(key);
    const { written } = yield* captureRootRunTermination({
      key,
      shouldFinalizeRun: () => Effect.succeed(true),
      events: () =>
        Stream.make(backgroundTurnItemEvent(ids, "command_execution", "running", 1)).pipe(
          Stream.concat(
            Stream.fail({
              _tag: "ProviderAdapterEventStreamError",
              driver,
              providerSessionId: ProviderSessionId.make(`session:${key}`),
              raisedByGoat: "bad",
            } as never),
          ),
        ),
    });
    assert.isUndefined(written.find((item) => item.id === ids.itemId));
  }),
);

it.effect.each([{ local: false }, { local: true }] as const)(
  "settles only an inherited command on real runtime death (%o)",
  ({ local }) =>
    Effect.gen(function* () {
      const key = `inherited-lost-${local}`;
      const ids = backgroundScenarioIds(key);
      const priorRunId = RunId.make(`run:${key}:prior`);
      const base = makeRunOwnedSubagentTurnItemFixture({
        ids,
        providerInstanceId: ProviderInstanceId.make("codex"),
        childThreadId: ids.childThreadId,
        driver,
        status: "running",
      });
      const command = {
        ...base,
        type: "command_execution" as const,
        input: "sleep",
        runId: priorRunId,
      };
      const subagent = { ...base, id: ids.childItemId, runId: priorRunId };
      const other = {
        ...command,
        id: TurnItemId.make(`${ids.itemId}:other`),
        threadId: ids.childThreadId,
      };
      const { written } = yield* captureRootRunTermination({
        key,
        shouldFinalizeRun: () => Effect.succeed(true),
        initialItems: [command, subagent, other],
        inherited: [
          { id: command.id, runId: priorRunId },
          { id: subagent.id, runId: priorRunId },
          { id: other.id, runId: priorRunId },
        ],
        events: () =>
          Stream.fail(
            new ProviderAdapter.ProviderAdapterEventStreamError({
              driver,
              providerSessionId: ProviderSessionId.make(`session:${key}`),
              ...(local ? { raisedByGoat: true } : {}),
              cause: "provider stream failure",
            }),
          ),
      });
      const ended = written.filter((item) => item.id === command.id);
      assert.equal(ended.length, local ? 0 : 1);
      if (!local) assert.equal(ended[0]?.status, "interrupted");
      assert.isUndefined(written.find((item) => item.id === subagent.id || item.id === other.id));
    }),
);

it.effect("does not interrupt a provider when ingestion fails before the root turn is known", () =>
  Effect.gen(function* () {
    const interrupts = yield* Ref.make(0);
    const { observed } = yield* captureRootRunTermination({
      key: "unknown-turn-stream-error",
      initialProviderTurnId: null,
      shouldFinalizeRun: () => Effect.succeed(true),
      events: () =>
        Stream.fail(
          new ProviderAdapter.ProviderAdapterEventStreamError({
            driver,
            providerSessionId: ProviderSessionId.make("session:unknown-turn"),
            cause: "provider process exited",
          }),
        ),
      interruptTurn: () => Ref.update(interrupts, (count) => count + 1),
    });
    assert.equal(yield* Ref.get(interrupts), 0);
    assert.deepEqual(observed, ["run:failed", "pull-requests-refreshed"]);
  }),
);

// The server browser keeps an agent's tab focused for exactly this span.
it.effect.each(["completed", "failed"] as const)(
  "reports the thread executing until its %s run's event consumer ends",
  (outcome) =>
    Effect.gen(function* () {
      const gate = yield* Deferred.make<void>();
      const { previewActivityEnded } = yield* captureRootRunTermination({
        key: `preview-activity:${outcome}`,
        shouldFinalizeRun: () => Effect.succeed(true),
        events: (ids) =>
          Stream.fromEffect(Deferred.await(gate)).pipe(
            Stream.flatMap(() =>
              outcome === "completed"
                ? Stream.make(rootTerminalEvent(ids, "completed"))
                : Stream.fail(
                    new ProviderAdapter.ProviderAdapterEventStreamError({
                      driver,
                      providerSessionId: ProviderSessionId.make("session:exited"),
                      cause: "provider process exited",
                    }),
                  ),
            ),
          ),
        afterStart: () =>
          Effect.gen(function* () {
            const activity = yield* PreviewAgentActivity.PreviewAgentActivity;
            assert.isTrue(
              yield* activity.active(ThreadId.make(`thread:preview-activity:${outcome}`)),
            );
            yield* Deferred.succeed(gate, undefined);
          }),
      });
      assert.isTrue(previewActivityEnded);
    }),
);

// Background commands outlive the turn; only the root and its children hold preview focus.
it.effect.each([
  { name: "ends once the root turn finishes beside background work", openSubagent: false },
  { name: "stays while a run-owned subagent continues", openSubagent: true },
])("preview activity $name", ({ openSubagent }) =>
  Effect.gen(function* () {
    const key = `preview-activity:background:${openSubagent}`;
    const consumerWaiting = yield* Deferred.make<void>();
    const release = yield* Deferred.make<void>();
    const providerInstanceId = ProviderInstanceId.make("codex");
    yield* captureRootRunTermination({
      key,
      shouldFinalizeRun: () => Effect.succeed(true),
      hasPendingBackgroundWorkForThread: () => Effect.succeed(true),
      events: (ids) =>
        Stream.concat(
          Stream.fromIterable([
            ...(openSubagent
              ? [
                  {
                    type: "subagent.updated",
                    driver,
                    subagent: makeRunOwnedSubagentFixture({
                      ids,
                      providerInstanceId,
                      childThreadId: ids.childThreadId,
                      driver,
                      status: "running",
                    }),
                  } as const,
                ]
              : []),
            rootTerminalEvent(ids, "completed"),
          ] satisfies ReadonlyArray<ProviderAdapter.ProviderAdapterV2Event>),
          Stream.fromEffect(
            Deferred.succeed(consumerWaiting, undefined).pipe(
              Effect.andThen(Deferred.await(release)),
            ),
          ).pipe(Stream.drain),
        ),
      afterStart: (closed) =>
        Effect.gen(function* () {
          yield* Deferred.await(consumerWaiting);
          assert.isFalse(yield* Deferred.isDone(closed));
          const activity = yield* PreviewAgentActivity.PreviewAgentActivity;
          assert.equal(yield* activity.active(ThreadId.make(`thread:${key}`)), openSubagent);
          yield* Deferred.succeed(release, undefined);
        }),
    });
  }),
);

it.effect("fails the run when its event stream ends without a root terminal", () =>
  Effect.gen(function* () {
    const { observed, finalEvents } = yield* captureRootRunTermination({
      key: "stream-end-without-terminal",
      shouldFinalizeRun: () => Effect.succeed(true),
      events: () => Stream.empty,
    });
    assert.deepEqual(observed, ["run:failed", "pull-requests-refreshed"]);
    assert.equal(
      finalEvents.find((event) => event.type === "provider-thread.updated")?.payload.status,
      "idle",
    );
  }),
);

it.effect("leaves the run to restart recovery when shutdown interrupts its event stream", () =>
  Effect.gen(function* () {
    const { written, observed } = yield* captureRootRunTermination({
      key: "stream-end:shutdown",
      shouldFinalizeRun: () => Effect.succeed(true),
      events: () => Stream.failCause(Cause.interrupt()),
    });
    assert.deepEqual(written, []);
    assert.deepEqual(observed, []);
  }),
);

it.effect("does not start a turn whose run settled during the app context read", () =>
  Effect.gen(function* () {
    const contextReadStarted = yield* Deferred.make<void>();
    const runFailed = yield* Deferred.make<void>();
    const current = yield* Ref.make(true);
    const providerCalls = yield* Ref.make(0);
    const { observed } = yield* captureRootRunTermination({
      key: "stream-end:context-read",
      shouldStartProviderTurn: () => Ref.get(current),
      shouldFinalizeRun: () => Ref.get(current),
      events: () => Stream.unwrap(Deferred.await(contextReadStarted).pipe(Effect.as(Stream.empty))),
      appContext: Deferred.succeed(contextReadStarted, undefined).pipe(
        Effect.andThen(Deferred.await(runFailed)),
        Effect.as([]),
      ),
      refreshAfterTurn: Ref.set(current, false).pipe(
        Effect.andThen(Deferred.succeed(runFailed, undefined)),
      ),
      startTurn: () => Ref.update(providerCalls, (count) => count + 1),
    });
    assert.deepEqual(observed, ["run:failed", "pull-requests-refreshed"]);
    assert.equal(yield* Ref.get(providerCalls), 0);
  }),
);

it.effect("stops a provider turn reported live before its start failed, then fails the run", () =>
  Effect.gen(function* () {
    // #489: a restart continuation's turn/start failed after Codex had already
    // reported the turn. The run failed, but the native turn kept running and
    // swallowed the next run on the thread, which then stayed running forever.
    const announced = yield* Deferred.make<void>();
    const interrupted = yield* Ref.make<ReadonlyArray<ProviderTurnId>>([]);
    const { observed, written, finalEvents } = yield* captureRootRunTermination({
      key: "start-failure:announced-turn",
      shouldFinalizeRun: () => Effect.succeed(true),
      events: (ids) =>
        Stream.make({
          type: "provider_turn.updated",
          driver,
          threadId: ids.threadId,
          providerTurn: {
            id: ids.rootProviderTurnId,
            providerThreadId: ids.providerThreadId,
            nodeId: ids.rootNodeId,
            runAttemptId: ids.attemptId,
            nativeTurnRef: null,
            ordinal: 1,
            status: "running",
            startedAt: null,
            completedAt: null,
          },
        } satisfies ProviderAdapter.ProviderAdapterV2Event).pipe(
          // The stream pulls this only after the turn update was ingested.
          Stream.concat(
            Stream.fromEffect(Deferred.succeed(announced, undefined)).pipe(Stream.drain),
          ),
          Stream.concat(Stream.never),
        ),
      startTurn: (turnInput) =>
        Deferred.await(announced).pipe(
          Effect.andThen(
            Effect.fail(
              new ProviderAdapter.ProviderAdapterTurnStartError({
                driver,
                threadId: turnInput.threadId,
                providerThreadId: turnInput.providerThread.id,
                runId: turnInput.runId,
                cause: "turn/start failed after turn/started",
              }),
            ),
          ),
        ),
      interruptTurn: ({ providerTurnId }) =>
        Ref.update(interrupted, (current) => [...current, providerTurnId]),
    });
    assert.deepEqual(yield* Ref.get(interrupted), [
      backgroundScenarioIds("start-failure:announced-turn").rootProviderTurnId,
    ]);
    assert.deepEqual(observed, ["run:failed", "pull-requests-refreshed"]);
    const error = written.find((item) => item.type === "error");
    assert.include(error?.failure.message ?? "", "provider could not start this turn");
    const providerTurn = finalEvents.find((event) => event.type === "provider-turn.updated");
    assert.equal(
      providerTurn?.payload.id,
      backgroundScenarioIds("start-failure:announced-turn").rootProviderTurnId,
    );
    assert.equal(providerTurn?.payload.status, "failed");
    assert.notEqual(providerTurn?.payload.completedAt, null);
  }),
);

it.effect("does not stop a provider turn when the start fails before one is reported", () =>
  Effect.gen(function* () {
    const interrupted = yield* Ref.make(0);
    const { observed } = yield* captureRootRunTermination({
      key: "start-failure:no-turn",
      shouldFinalizeRun: () => Effect.succeed(true),
      events: () => Stream.never,
      startTurn: (turnInput) =>
        Effect.fail(
          new ProviderAdapter.ProviderAdapterTurnStartError({
            driver,
            threadId: turnInput.threadId,
            providerThreadId: turnInput.providerThread.id,
            runId: turnInput.runId,
            cause: "provider rejected the turn",
          }),
        ),
      interruptTurn: () => Ref.update(interrupted, (count) => count + 1),
    });
    assert.equal(yield* Ref.get(interrupted), 0);
    assert.deepEqual(observed, ["run:failed", "pull-requests-refreshed"]);
  }),
);

it.effect("keeps completed runs completed when pull request refresh fails", () =>
  Effect.gen(function* () {
    const { observed } = yield* captureRootRunTermination({
      key: "pull-request-refresh:refresh-failure",
      shouldFinalizeRun: () => Effect.succeed(true),
      events: (ids) => Stream.make(rootTerminalEvent(ids, "completed")),
      refreshAfterTurn: Effect.die("refresh failed"),
    });
    assert.deepEqual(observed, ["run:waiting", "pull-requests-refreshed"]);
  }),
);

it.effect.each(["completed", "failed"] as const)(
  "persists a background-task roster clear that arrives after a %s turn",
  (status) =>
    Effect.gen(function* () {
      const pending = yield* Ref.make(true);
      const ingested = yield* Ref.make<Array<ProviderAdapter.ProviderAdapterV2Event>>([]);
      yield* captureRootRunTermination({
        key: `roster-clear-${status}`,
        shouldFinalizeRun: () => Effect.succeed(true),
        hasPendingBackgroundWorkForThread: () => Ref.get(pending),
        events: (ids) => {
          const runningBuild: OrchestrationV2PendingBackgroundTask = {
            taskId: "running-build",
            kind: "command",
          };
          const roster = (hasTask: boolean): ProviderAdapter.ProviderAdapterV2Event => {
            const pendingBackgroundTasks: ReadonlyArray<OrchestrationV2PendingBackgroundTask> =
              hasTask ? [runningBuild] : [];
            return {
              type: "provider_thread.updated",
              driver,
              providerThread: {
                id: ids.providerThreadId,
                driver,
                appThreadId: ids.threadId,
                pendingBackgroundTasks,
              } as OrchestrationV2ProviderThread,
            };
          };
          return Stream.fromIterable([roster(true), rootTerminalEvent(ids, status), roster(false)]);
        },
        // The adapter clears its live roster before ingestion reaches the queued clear.
        beforeTerminalWrite: () => Ref.set(pending, false).pipe(Effect.as(true)),
        ingestNormalized: (input) =>
          Ref.update(ingested, (all) => [...all, input.event]).pipe(
            Effect.as(
              input.event.type === "provider_thread.updated"
                ? [{} as OrchestrationV2StoredEvent]
                : [],
            ),
          ),
      });
      const rosters = (yield* Ref.get(ingested)).flatMap((event) =>
        event.type === "provider_thread.updated"
          ? [event.providerThread.pendingBackgroundTasks]
          : [],
      );
      assert.deepEqual(rosters.at(-1), [], "an ended task must leave the persisted roster");
    }),
);

export function captureRootRunTermination(input: {
  readonly streamingCheckpoints?: boolean;
  readonly key: string;
  readonly oomKilled?: boolean;
  readonly shouldFinalizeRun: () => Effect.Effect<boolean, ProjectionStore.ProjectionStoreV2Error>;
  readonly rejectTerminalWrite?: boolean;
  readonly hasUnpairedRunInterruptRequest?: () => Effect.Effect<boolean, never>;
  readonly loadRunInterruptReason?: () => Effect.Effect<string | undefined, never>;
  readonly hasPendingBackgroundWorkForThread?: ProviderAdapter.ProviderAdapterV2SessionRuntime["hasPendingBackgroundWorkForThread"];
  readonly seedOpenSubagent?: boolean;
  readonly events?: (
    ids: BackgroundScenarioIds,
  ) => Stream.Stream<
    ProviderAdapter.ProviderAdapterV2Event,
    ProviderAdapter.ProviderAdapterV2Error
  >;
  readonly startTurn?: ProviderAdapter.ProviderAdapterV2SessionRuntime["startTurn"];
  readonly interruptTurn?: ProviderAdapter.ProviderAdapterV2SessionRuntime["interruptTurn"];
  readonly messageText?: string;
  readonly initialProviderTurnId?: ProviderTurnId | null;
  readonly refreshAfterTurn?: Effect.Effect<void>;
  readonly shouldStartProviderTurn?: RunExecutionService.RunExecutionServiceV2StartRootRunInput["shouldStartProviderTurn"];
  readonly appContext?: ReturnType<McpAppModelContext.McpAppModelContext["Service"]["forThread"]>;
  readonly ingestNormalized?: ProviderEventIngestor.ProviderEventIngestorV2["Service"]["ingestNormalized"];
  readonly beforeTerminalWrite?: (
    request: Parameters<EventSink.EventSinkV2["Service"]["writeIfRunCurrent"]>[0],
  ) => Effect.Effect<boolean, EventSink.EventSinkV2Error>;
  readonly afterStart?: (
    closed: Deferred.Deferred<void>,
  ) => Effect.Effect<void, never, PreviewAgentActivity.PreviewAgentActivity>;
  /** Changes the stored rows after the provider reported them, as a concurrent Stop does. */
  readonly settleStored?: (
    work: RunExecutionService.UnsettledWork,
  ) => RunExecutionService.UnsettledWork;
  readonly inherited?: ReadonlyArray<{ readonly id: TurnItemId; readonly runId: RunId }>;
  readonly initialItems?: ReadonlyArray<OrchestrationV2TurnItem>;
}) {
  return Effect.gen(function* () {
    const ids = backgroundScenarioIds(input.key);
    // The rows the provider's events stored, which the run reads back when its runtime is lost.
    const stored = {
      subagents: new Map<string, OrchestrationV2Subagent>(),
      nodes: new Map<string, OrchestrationV2ExecutionNode>(),
      turnItems: new Map<string, OrchestrationV2TurnItem>(),
    };
    for (const item of input.initialItems ?? []) stored.turnItems.set(item.id, item);
    const store = (event: ProviderAdapter.ProviderAdapterV2Event) =>
      Effect.sync(() => {
        if (event.type === "subagent.updated")
          stored.subagents.set(event.subagent.id, event.subagent);
        if (event.type === "node.updated") stored.nodes.set(event.node.id, event.node);
        if (event.type === "turn_item.updated")
          stored.turnItems.set(event.turnItem.id, event.turnItem);
      });
    const loadUnsettledWork = (threadId: ThreadId) =>
      Effect.sync(() => {
        const work = {
          subagents: [...stored.subagents.values()].filter((row) => row.threadId === threadId),
          nodes: [...stored.nodes.values()].filter((row) => row.threadId === threadId),
          turnItems: [...stored.turnItems.values()].filter((row) => row.threadId === threadId),
        };
        return input.settleStored?.(work) ?? work;
      });
    const providerInstanceId = ProviderInstanceId.make("codex");
    const runningSubagent = makeRunOwnedSubagentFixture({
      ids,
      providerInstanceId,
      childThreadId: ids.childThreadId,
      driver,
      status: "running",
    });
    const writtenItems = yield* Ref.make<ReadonlyArray<OrchestrationV2TurnItem>>([]);
    const finalEvents = yield* Ref.make<ReadonlyArray<OrchestrationV2DomainEvent>>([]);
    const observed = yield* Ref.make<ReadonlyArray<string>>([]);
    const submittedEffects = yield* Ref.make<ReadonlyArray<PendingOrchestrationEffectV2>>([]);
    const committedEffects = yield* Ref.make<ReadonlyArray<PendingOrchestrationEffectV2>>([]);
    const ingestionDone = yield* Deferred.make<void>();
    const captureTurnItem = (payload: OrchestrationV2TurnItem) =>
      Ref.update(writtenItems, (current) => [...current, payload]);
    const captureFinalEvents = (events: ReadonlyArray<OrchestrationV2DomainEvent>) =>
      Effect.gen(function* () {
        yield* Ref.update(finalEvents, (current) => [...current, ...events]);
        for (const event of events) {
          if (event.type === "turn-item.updated") {
            yield* captureTurnItem(event.payload);
          }
          if (event.type === "run.updated") {
            yield* Ref.update(observed, (current) => [...current, `run:${event.payload.status}`]);
          }
        }
      });
    const layerTest = RunExecutionService.layer.pipe(
      Layer.provide(
        Layer.mergeAll(
          Layer.succeed(AgentScope, {
            ...AgentScope.defaultValue(),
            oomKilled: () => Effect.succeed(input.oomKilled === true),
          }),
          Layer.mock(McpAppModelContext.McpAppModelContext)({
            forThread: () => input.appContext ?? Effect.succeed([]),
          }),
          RemoteReportInbox.layerEmpty,
          Layer.mock(CheckpointService.CheckpointServiceV2)({ captureBaseline: () => Effect.void }),
          layerTurnItemPositionsTest,
          mockEventSink({
            write: (payload) =>
              Effect.gen(function* () {
                for (const event of payload.events) {
                  if (event.type === "turn-item.updated") {
                    yield* captureTurnItem(event.payload);
                  }
                }
                return [];
              }),
            writeWithEffects: (payload) =>
              Effect.gen(function* () {
                yield* Ref.update(submittedEffects, (current) => [...current, ...payload.effects]);
                yield* Ref.update(committedEffects, (current) => [...current, ...payload.effects]);
                yield* captureFinalEvents(payload.events);
                return [];
              }),
            writeIfRunCurrent: (payload) =>
              Effect.gen(function* () {
                const effects = payload.effects ?? [];
                yield* Ref.update(submittedEffects, (current) => [...current, ...effects]);
                if (
                  input.rejectTerminalWrite === true ||
                  (input.beforeTerminalWrite !== undefined &&
                    !(yield* input.beforeTerminalWrite(payload)))
                ) {
                  return { committed: false, storedEvents: [] };
                }
                yield* Ref.update(committedEffects, (current) => [...current, ...effects]);
                yield* captureFinalEvents(payload.events);
                return { committed: true, storedEvents: [] };
              }),
            // Committed only against the row that was read, as the real conditional writes are.
            writeIfSubagentUnchanged: (payload) =>
              stored.subagents.get(payload.expected.id) === payload.expected
                ? captureFinalEvents(payload.events).pipe(
                    Effect.as({ committed: true, storedEvents: [] }),
                  )
                : Effect.succeed({ committed: false, storedEvents: [] }),
            writeIfTurnItemUnchanged: (payload) =>
              stored.turnItems.get(payload.expected.id) === payload.expected
                ? captureFinalEvents(payload.events).pipe(
                    Effect.as({ committed: true, storedEvents: [] }),
                  )
                : Effect.succeed({ committed: false, storedEvents: [] }),
          }),
          Layer.merge(IdAllocator.layer, ThreadCommandExecutor.layer),
          Layer.mock(ProviderEventIngestor.ProviderEventIngestorV2)({
            ingestNormalized: (request) =>
              store(request.event).pipe(
                Effect.andThen(input.ingestNormalized?.(request) ?? Effect.succeed([])),
              ),
            flushCheckpoints: () => Effect.void,
          }),
          ServerSettings.layerTest({ streamingCheckpoints: input.streamingCheckpoints ?? false }),
          Layer.succeed(RunFinalizationService.RunFinalizationObserver, {
            refresh: () => Effect.void,
            refreshAfterTurn: () =>
              Ref.update(observed, (current) => [...current, "pull-requests-refreshed"]).pipe(
                Effect.andThen(input.refreshAfterTurn ?? Effect.void),
              ),
          }),
        ),
      ),
      Layer.provideMerge(PreviewAgentActivity.layer),
    );

    const previewActivityEnded = yield* Effect.gen(function* () {
      const runExecution = yield* RunExecutionService.RunExecutionServiceV2;
      yield* runExecution.startRootRun({
        commandId: CommandId.make(`command:${input.key}`),
        appThread: rootAppThread(ids.threadId),
        providerSessionId: ProviderSessionId.make(`session:${input.key}`),
        session: {
          driver,
          events: Stream.empty,
          subscribeEvents: Effect.succeed({
            events:
              input.events?.(ids) ??
              Stream.fromIterable([
                ...(input.seedOpenSubagent
                  ? [
                      { type: "subagent.updated", driver, subagent: runningSubagent } as const,
                      {
                        type: "node.updated",
                        driver,
                        node: makeRunOwnedSubagentNodeFixture({ ids, status: "running" }),
                      } as const,
                      {
                        type: "turn_item.updated",
                        driver,
                        turnItem: makeRunOwnedSubagentTurnItemFixture({
                          ids,
                          providerInstanceId,
                          childThreadId: ids.childThreadId,
                          driver,
                          status: "running",
                        }),
                      } as const,
                    ]
                  : []),
                rootTerminalEvent(ids, "interrupted"),
              ] satisfies ReadonlyArray<ProviderAdapter.ProviderAdapterV2Event>),
            close: Deferred.succeed(ingestionDone, undefined),
          }),
          startTurn: input.startTurn ?? (() => Effect.void),
          interruptTurn: input.interruptTurn ?? (() => Effect.void),
          hasPendingBackgroundWorkForThread: input.hasPendingBackgroundWorkForThread,
        } as unknown as ProviderAdapter.ProviderAdapterV2SessionRuntime,
        run: {
          id: ids.runId,
          threadId: ids.threadId,
          ordinal: 1,
          providerInstanceId,
        } as OrchestrationV2Run,
        rootNode: {
          id: ids.rootNodeId,
          providerTurnId: ids.rootProviderTurnId,
        } as OrchestrationV2ExecutionNode,
        checkpointScope: {
          id: CheckpointScopeId.make(`checkpoint-scope:${input.key}`),
        } as OrchestrationV2CheckpointScope,
        providerThread: {
          id: ids.providerThreadId,
          driver,
        } as OrchestrationV2ProviderThread,
        attempt: {
          id: ids.attemptId,
          providerTurnId:
            input.initialProviderTurnId === undefined
              ? ids.rootProviderTurnId
              : input.initialProviderTurnId,
        } as OrchestrationV2RunAttempt,
        attemptId: ids.attemptId,
        providerTurnOrdinal: 1,
        shouldFinalizeRun: input.shouldFinalizeRun,
        loadUnsettledWork,
        ...(input.inherited === undefined
          ? {}
          : { loadInheritedBackgroundTurnItems: () => Effect.succeed(input.inherited!) }),
        ...(input.loadRunInterruptReason === undefined
          ? {}
          : { loadRunInterruptReason: input.loadRunInterruptReason }),
        ...(input.shouldStartProviderTurn === undefined
          ? {}
          : { shouldStartProviderTurn: input.shouldStartProviderTurn }),
        ...(input.hasUnpairedRunInterruptRequest === undefined
          ? {}
          : {
              hasUnpairedRunInterruptRequest: input.hasUnpairedRunInterruptRequest,
            }),
        ...(input.loadRunInterruptReason === undefined
          ? {}
          : { loadRunInterruptReason: input.loadRunInterruptReason }),
        message: {
          messageId: MessageId.make(`message:${input.key}`),
          text: input.messageText ?? "interrupt projection",
          attachments: [],
          createdBy: "user",
          creationSource: "web",
        },
        modelSelection: { instanceId: providerInstanceId, model: "gpt-5.4" },
        runtimePolicy: {
          runtimeMode: "full-access",
          interactionMode: "default",
          cwd: process.cwd(),
          approvalPolicy: "never",
          sandboxPolicy: {
            type: "readOnly",
            access: { type: "fullAccess" },
            networkAccess: false,
          },
        },
      });
      yield* input.afterStart?.(ingestionDone) ?? Effect.void;
      yield* Deferred.await(ingestionDone);
      const activity = yield* PreviewAgentActivity.PreviewAgentActivity;
      return !(yield* activity.active(ids.threadId));
    }).pipe(Effect.provide(layerTest));
    return {
      previewActivityEnded,
      written: yield* Ref.get(writtenItems),
      finalEvents: yield* Ref.get(finalEvents),
      observed: yield* Ref.get(observed),
      submittedEffects: yield* Ref.get(submittedEffects),
      committedEffects: yield* Ref.get(committedEffects),
    };
  });
}

function runBackgroundItemScenario(
  key: string,
  makeEvents: (ids: BackgroundScenarioIds) => ReadonlyArray<ProviderAdapter.ProviderAdapterV2Event>,
  options?: {
    readonly keepEventStreamOpen?: boolean;
    readonly closeDeadline?: Duration.Input;
    readonly hasPendingBackgroundWorkForThread?: (
      providerThread: OrchestrationV2ProviderThread,
    ) => Effect.Effect<boolean>;
    readonly loadInheritedBackgroundTurnItems?: () => Effect.Effect<
      ReadonlyArray<{ readonly id: TurnItemId; readonly runId: RunId }>
    >;
    readonly onSubscribe?: Effect.Effect<void>;
    readonly onEventsConsumed?: Effect.Effect<void>;
    // Owner-gated root snapshots store nothing, as after a newer run claims the thread.
    readonly onIngest?: (event: ProviderAdapter.ProviderAdapterV2Event) => Effect.Effect<void>;
    readonly providerThreadOwnerLost?: boolean;
    readonly afterEvents?: (
      activity: PreviewAgentActivity.PreviewAgentActivity["Service"],
    ) => Effect.Effect<void>;
    readonly onFinalized?: (
      events: ReadonlyArray<OrchestrationV2DomainEvent>,
    ) => Effect.Effect<void>;
  },
) {
  return Effect.gen(function* () {
    const ids = backgroundScenarioIds(key);
    const providerInstanceId = ProviderInstanceId.make("codex");
    const observed = yield* Ref.make<ReadonlyArray<string>>([]);
    const ingestionDone = yield* Deferred.make<void>();
    const previewActivity = yield* PreviewAgentActivity.PreviewAgentActivity.pipe(
      Effect.provide(PreviewAgentActivity.layer),
    );
    const layerTest = RunExecutionService.layer.pipe(
      Layer.provide(
        Layer.mergeAll(
          McpAppModelContext.layerEmpty,
          RemoteReportInbox.layerEmpty,
          Layer.succeed(PreviewAgentActivity.PreviewAgentActivity, previewActivity),
          Layer.mock(CheckpointService.CheckpointServiceV2)({ captureBaseline: () => Effect.void }),
          layerTurnItemPositionsTest,
          mockEventSink({
            write: () => Effect.succeed([]),
            writeWithEffects: (input) =>
              Effect.gen(function* () {
                if (
                  input.events.some(
                    (event) => event.type === "run.updated" && event.runId === ids.runId,
                  )
                ) {
                  yield* Ref.update(observed, (current) => [...current, "root-finalized"]);
                  yield* options?.onFinalized?.(input.events) ?? Effect.void;
                }
                return [];
              }),
            writeIfRunCurrent: () => Effect.succeed({ committed: true, storedEvents: [] }),
          }),
          Layer.merge(IdAllocator.layer, ThreadCommandExecutor.layer),
          Layer.mock(ProviderEventIngestor.ProviderEventIngestorV2)({
            ingestNormalized: (input) =>
              Effect.gen(function* () {
                const event = input.event;
                yield* options?.onIngest?.(event) ?? Effect.void;
                if (event.type === "turn_item.updated") {
                  yield* Ref.update(observed, (current) => [
                    ...current,
                    `turn_item:${event.turnItem.status}`,
                  ]);
                }
                if (event.type === "subagent.updated") {
                  yield* Ref.update(observed, (current) => [
                    ...current,
                    `subagent:${event.subagent.status}`,
                  ]);
                }
                return event.type === "provider_thread.updated" &&
                  !(options?.providerThreadOwnerLost === true && input.writeIfProviderThreadOwner)
                  ? [{} as OrchestrationV2StoredEvent]
                  : [];
              }),
          }),
          ServerSettings.layerTest(),
        ),
      ),
    );

    yield* Effect.gen(function* () {
      const runExecution = yield* RunExecutionService.RunExecutionServiceV2;
      yield* runExecution.startRootRun({
        commandId: CommandId.make(`command:${key}`),
        appThread: rootAppThread(ids.threadId),
        providerSessionId: ProviderSessionId.make(`session:${key}`),
        session: {
          events: Stream.empty,
          ...(options?.hasPendingBackgroundWorkForThread === undefined
            ? {}
            : { hasPendingBackgroundWorkForThread: options.hasPendingBackgroundWorkForThread }),
          subscribeEvents: Effect.gen(function* () {
            yield* options?.onSubscribe ?? Effect.void;
            const events = Stream.fromIterable(makeEvents(ids)).pipe(
              Stream.concat(
                Stream.fromEffect(
                  Effect.andThen(
                    options?.onEventsConsumed ?? Effect.void,
                    options?.afterEvents?.(previewActivity) ?? Effect.void,
                  ),
                ).pipe(Stream.drain),
              ),
            );
            return {
              events:
                options?.keepEventStreamOpen === true
                  ? events.pipe(Stream.concat(Stream.never))
                  : events,
              close: Deferred.succeed(ingestionDone, undefined),
            };
          }),
          startTurn: () => Effect.void,
        } as unknown as ProviderAdapter.ProviderAdapterV2SessionRuntime,
        run: {
          id: ids.runId,
          threadId: ids.threadId,
          ordinal: 1,
          providerInstanceId,
        } as OrchestrationV2Run,
        rootNode: { id: ids.rootNodeId } as OrchestrationV2ExecutionNode,
        checkpointScope: {
          id: CheckpointScopeId.make(`checkpoint-scope:${key}`),
        } as OrchestrationV2CheckpointScope,
        providerThread: {
          id: ids.providerThreadId,
          driver,
        } as OrchestrationV2ProviderThread,
        attempt: {
          id: ids.attemptId,
          providerTurnId: ids.rootProviderTurnId,
        } as OrchestrationV2RunAttempt,
        attemptId: ids.attemptId,
        ...(options?.loadInheritedBackgroundTurnItems === undefined
          ? {}
          : {
              loadInheritedBackgroundTurnItems: options.loadInheritedBackgroundTurnItems,
            }),
        providerTurnOrdinal: 1,
        message: {
          messageId: MessageId.make(`message:${key}:user`),
          text: "Start a background item and finish.",
          attachments: [],
          createdBy: "user",
          creationSource: "web",
        },
        modelSelection: { instanceId: providerInstanceId, model: "gpt-5.4" },
        runtimePolicy: {
          runtimeMode: "full-access",
          interactionMode: "default",
          cwd: process.cwd(),
          approvalPolicy: "never",
          sandboxPolicy: {
            type: "readOnly",
            access: { type: "fullAccess" },
            networkAccess: false,
          },
        },
      });
    }).pipe(Effect.provide(layerTest));

    const closed = yield* Deferred.await(ingestionDone).pipe(
      Effect.timeoutOption(options?.closeDeadline ?? "2 seconds"),
    );
    assert.isTrue(Option.isSome(closed), "event ingestion fiber did not finish");
    return yield* Ref.get(observed);
  });
}

it.effect("keeps a failed root's still-running native children live while the run settles", () =>
  Effect.gen(function* () {
    const finalized = yield* Ref.make<ReadonlyArray<OrchestrationV2DomainEvent>>([]);
    const childTurn = (
      ids: BackgroundScenarioIds,
      status: "running" | "completed",
    ): ProviderAdapter.ProviderAdapterV2Event =>
      ({
        type: "provider_turn.updated",
        driver,
        threadId: ids.childThreadId,
        providerTurn: {
          id: ProviderTurnId.make(`${ids.rootProviderTurnId}:child`),
          providerThreadId: ProviderThreadId.make(`${ids.providerThreadId}:child`),
          nodeId: NodeId.make(`${ids.subagentNodeId}:child-root`),
          runAttemptId: null,
          status,
        },
      }) as ProviderAdapter.ProviderAdapterV2Event;
    const observed = yield* runBackgroundItemScenario(
      "failed-root-live-child",
      (ids) => [
        childThreadCreatedEvent(ids),
        subagentEvent(ids, "running"),
        childTurn(ids, "running"),
        { ...rootTerminalEvent(ids, "failed"), childTurnsContinue: true },
        subagentEvent(ids, "completed"),
        childTurn(ids, "completed"),
      ],
      {
        keepEventStreamOpen: true,
        onFinalized: (events) => Ref.set(finalized, events),
      },
    );

    assert.deepEqual(observed, ["subagent:running", "root-finalized", "subagent:completed"]);
    const written = yield* Ref.get(finalized);
    assert.deepEqual(
      written.flatMap((event) => (event.type === "run.updated" ? [event.payload.status] : [])),
      ["failed"],
    );
    assert.isFalse(
      written.some((event) => event.type === "subagent.updated"),
      "a child that outlives the failed root must not be settled with it",
    );
  }),
);

it.effect.each([null, "run:nested-sdk"] as const)(
  "releases a settled run when its live child transfers to another run (%s)",
  (nestedRunId) =>
    Effect.gen(function* () {
      const consumed = yield* Deferred.make<void>();
      const result = yield* Effect.raceFirst(
        runBackgroundItemScenario(
          "child-transfer-release",
          (ids) => {
            const running = subagentEvent(ids, "running");
            if (running.type !== "subagent.updated") throw new Error("Missing subagent");
            const linked = {
              ...running,
              subagent: {
                ...running.subagent,
                origin: "provider_native" as const,
                childThreadId: ids.childThreadId,
                providerThreadId: null,
              },
            };
            return [
              childThreadCreatedEvent(ids),
              linked,
              {
                ...linked,
                subagent: {
                  ...linked.subagent,
                  id: NodeId.make("node:child-transfer-release:nested"),
                  threadId: ids.childThreadId,
                  runId: nestedRunId === null ? null : RunId.make(nestedRunId),
                  childThreadId: null,
                },
              },
              childBackgroundTurnItemEvent(ids, "running", 1),
              rootTerminalEvent(ids, "completed"),
              { ...linked, subagent: { ...linked.subagent, runId: RunId.make("run:replacement") } },
            ];
          },
          {
            keepEventStreamOpen: true,
            onEventsConsumed: Deferred.succeed(consumed, undefined).pipe(Effect.asVoid),
          },
        ).pipe(Effect.map(Option.some)),
        Deferred.await(consumed).pipe(Effect.as(Option.none())),
      );
      assert.isTrue(
        Option.isSome(result),
        "the transferred child must release its prior subscription",
      );
      if (Option.isSome(result))
        assert.deepEqual(result.value, [
          "subagent:running",
          "subagent:running",
          "turn_item:running",
          "root-finalized",
        ]);
    }),
);

it.effect.each([
  "accepted",
  "rejected",
  "skipped",
  "compact",
  "untracked-fence",
  "tracked-fence",
  "post-fence-stop",
] as const)("remote inbox survives %s correctly", (scenario) =>
  Effect.gen(function* () {
    const stoppedAtFence = scenario.endsWith("-fence");
    const sql = yield* SqlClient.SqlClient;
    for (const migration of [Migration0063, Migration0065, Migration0101]) yield* migration;
    const ids = backgroundScenarioIds(`remote-inbox-${scenario}`);
    const instanceId = ProviderInstanceId.make("codex");
    const seen = yield* Ref.make<ReadonlyArray<string>>([]);
    const started = yield* Deferred.make<void>();
    const closed = yield* Deferred.make<void>();
    yield* sql`INSERT INTO remote_report_inbox
        (origin_thread_id,correlation_id,kind,text,created_at)
        VALUES (${ids.threadId},'fixture','completed','quoted remote facts','2026-10-12')`;
    const testLayer = RunExecutionService.layer.pipe(
      Layer.provide(
        Layer.mergeAll(
          RemoteReportInbox.layer,
          McpAppModelContext.layerEmpty,
          PreviewAgentActivity.layer,
          layerTurnItemPositionsTest,
          Layer.mock(CheckpointService.CheckpointServiceV2)({
            captureBaseline: () => Effect.void,
          }),
          mockEventSink({
            write: () => Effect.succeed([]),
            writeWithEffects: () => Effect.succeed([]),
            writeIfRunCurrent: ({ attemptDelivery }) =>
              Effect.succeed({
                committed: !stoppedAtFence || attemptDelivery === undefined,
                storedEvents: [],
              }),
          }),
          Layer.merge(IdAllocator.layer, ThreadCommandExecutor.layer),
          Layer.mock(ProviderEventIngestor.ProviderEventIngestorV2)({
            ingestNormalized: () => Effect.succeed([]),
          }),
          ServerSettings.layerTest(),
        ),
      ),
    );
    yield* Effect.gen(function* () {
      const service = yield* RunExecutionService.RunExecutionServiceV2;
      const inbox = yield* RemoteReportInbox.RemoteReportInbox;
      const accept = (text: string) =>
        Ref.update(seen, (values) => [...values, text]).pipe(
          Effect.andThen(
            scenario === "rejected"
              ? Effect.fail(
                  new ProviderAdapter.ProviderAdapterTurnStartError({
                    driver,
                    threadId: ids.threadId,
                    providerThreadId: ids.providerThreadId,
                    runId: ids.runId,
                    cause: "fixture refusal",
                  }),
                )
              : Deferred.succeed(started, undefined),
          ),
          Effect.asVoid,
        );
      yield* service.startRootRun({
        commandId: CommandId.make("remote-inbox"),
        appThread: rootAppThread(ids.threadId),
        providerSessionId: ProviderSessionId.make("remote-inbox"),
        session: {
          events: Stream.empty,
          subscribeEvents: Effect.succeed({
            events: Stream.fromEffect(Deferred.await(started)).pipe(
              Stream.flatMap(() => Stream.succeed(rootTerminalEvent(ids, "completed"))),
            ),
            close: Deferred.succeed(closed, undefined),
          }),
          tracksInputDelivery: scenario === "tracked-fence" || scenario === "post-fence-stop",
          startTurn: (input: ProviderAdapter.ProviderAdapterV2TurnInput) =>
            Effect.gen(function* () {
              if (
                (scenario === "tracked-fence" || scenario === "post-fence-stop") &&
                !(yield* input.inputDelivery!.begin())
              )
                return;
              if (scenario === "post-fence-stop") return yield* input.inputDelivery!.skipped();
              yield* accept(input.message.text);
              yield* input.inputDelivery?.submitted() ?? Effect.void;
            }),
          compactThread: (input: ProviderAdapter.ProviderAdapterV2TurnInput) =>
            accept(input.message.text),
        } as unknown as ProviderAdapter.ProviderAdapterV2SessionRuntime,
        run: {
          id: ids.runId,
          threadId: ids.threadId,
          ordinal: 1,
          providerInstanceId: instanceId,
        } as OrchestrationV2Run,
        rootNode: { id: ids.rootNodeId } as OrchestrationV2ExecutionNode,
        checkpointScope: {
          id: CheckpointScopeId.make("remote-inbox"),
        } as OrchestrationV2CheckpointScope,
        providerThread: { id: ids.providerThreadId, driver } as OrchestrationV2ProviderThread,
        attempt: {
          id: ids.attemptId,
          providerTurnId: ids.rootProviderTurnId,
          ...(stoppedAtFence || scenario === "post-fence-stop" ? { inputDelivery: "unsent" } : {}),
        } as OrchestrationV2RunAttempt,
        attemptId: ids.attemptId,
        providerTurnOrdinal: 1,
        shouldStartProviderTurn: () => Effect.succeed(scenario !== "skipped"),
        message: {
          messageId: MessageId.make("remote-inbox"),
          text: scenario === "compact" ? "/compact" : "human request",
          attachments: [],
          createdBy: "user",
          creationSource: "web",
        },
        modelSelection: { instanceId, model: "gpt-5.4" },
        runtimePolicy: {
          runtimeMode: "full-access",
          interactionMode: "default",
          cwd: "/fixture",
          approvalPolicy: "never",
          sandboxPolicy: {
            type: "readOnly",
            access: { type: "fullAccess" },
            networkAccess: false,
          },
        },
      });
      if (scenario === "accepted" || scenario === "compact") yield* Deferred.await(closed);
      const pending = yield* inbox.pending(ids.threadId);
      assert.equal(pending.texts.length, scenario === "accepted" ? 0 : 1);
      const inputs = yield* Ref.get(seen);
      assert.deepEqual(
        inputs,
        scenario === "skipped" || stoppedAtFence || scenario === "post-fence-stop"
          ? []
          : [
              scenario === "compact"
                ? "/compact"
                : `${framePendingReports(["quoted remote facts"])}\n\nhuman request`,
            ],
      );
    }).pipe(Effect.provide(Layer.merge(testLayer, RemoteReportInbox.layer)));
  }).pipe(Effect.provide(NodeSqliteClient.layer({ filename: ":memory:" }))),
);

registerAgentOomRunCases(captureRootRunTermination, driver);
