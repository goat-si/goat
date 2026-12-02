import {
  interruptLostToolCalls,
  makeLostProviderWork,
  type UnsettledWork,
} from "./RunLostProviderWork.ts";
export type { UnsettledWork } from "./RunLostProviderWork.ts";
import { makeRunInputDelivery, submitProviderInput } from "./RunInputDelivery.ts";
import { hasNativeGoals } from "./providerTurnStartHelpers.ts";
import { providerTurnOperation } from "./RunExecutionTurnOperation.ts";
import { captureRunBaseline, type RunBaselineInput } from "./RunExecutionBaseline.ts";
import {
  type OpenRunOwnedSubagentProjection,
  isOpenExecutionNodeStatus,
  isRunOwnedSubagentTerminalStatus,
  emptyOpenRunOwnedSubagentProjection,
  withLinkedChildThreadId,
  cascadeTerminalizeRunOwnedSubagents,
} from "./RunOwnedSubagentProjection.ts";
export { cascadeTerminalizeRunOwnedSubagents } from "./RunOwnedSubagentProjection.ts";
import { backgroundCapableTurnItemTypes } from "./InheritedBackgroundTurnItems.ts";
export { selectInheritedBackgroundTurnItems } from "./InheritedBackgroundTurnItems.ts";
import { isTerminalProviderTurnStatus, isSettledTurnItemStatus } from "./providerTurnStatus.ts";
import {
  makeProviderEventRoutingState,
  routeProviderEvent,
  type ProviderEventRouteIdentity,
  type ProviderEventRoutingState,
  type InheritedBackgroundTurnItemRoute,
} from "./ProviderEventRouting.ts";
export { makeProviderEventRoutingState, routeProviderEvent } from "./ProviderEventRouting.ts";
export type {
  ProviderEventRouteIdentity,
  ProviderEventRoutingState,
  InheritedBackgroundTurnItemRoute,
} from "./ProviderEventRouting.ts";
import { withAgentOom } from "./agentOomFailure.ts";
import { AgentScope } from "@goat/shared/AgentScope";
import { repairSchedule } from "../retryJitter.ts";
import { runMemoryPrepareInput } from "./RunMemoryPrepareInput.ts";
import { runTurnPrepareInput } from "./RunTurnPrepareInput.ts";
export { runMemoryPrepareInput };
import * as RemoteReportInbox from "../remoteReports/RemoteReportInbox.ts";
import { turnText } from "./TurnDigest.ts";
import { makeAssistantStreamingFilter } from "./assistantStreaming.ts";
import {
  makeAssistantIdleWake,
  makePendingSnapshotHold,
  PENDING_SNAPSHOT_RECHECK_MS,
} from "./assistantIdleWake.ts";
import * as SessionReceiptHold from "./goat/SessionReceiptHold.ts";
import { resolveProjectSettings } from "@goat/shared/projectSettings";
import {
  isOrchestrationV2WorkActive,
  parseGoalCommand,
  isGoatBotSessionThreadId,
  CommandId,
  RunId,
  TurnItemId,
  type ModelSelection,
  type NodeId,
  type OrchestrationV2AppThread,
  type OrchestrationV2CheckpointScope,
  type OrchestrationV2ExecutionNode,
  type OrchestrationV2ProviderFailure,
  type OrchestrationV2ProviderThread,
  type OrchestrationV2ProviderTurn,
  type OrchestrationV2Run,
  type OrchestrationV2RunTerminationCause,
  type OrchestrationV2RunAttempt,
  type OrchestrationV2Subagent,
  type OrchestrationV2TurnItem,
  type ProviderSessionId,
  type ProviderThreadId,
  type ProviderTurnId,
  type RunAttemptId,
  type ThreadId,
} from "@goat/contracts";
import * as Context from "effect/Context";
import {
  CLOUD_DELIVERY_REJECTED_CODE,
  cloudTaskResultText,
} from "@goat/provider-core/server/cloudTask";
import * as Cause from "effect/Cause";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Ref from "effect/Ref";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";

import * as McpSessionRegistry from "../mcp/McpSessionRegistry.ts";
import * as McpAppModelContext from "../mcpApps/McpAppModelContext.ts";
import * as PreviewAgentActivity from "../preview/PreviewAgentActivity.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as CheckpointService from "./CheckpointService.ts";
import * as EventSink from "./EventSink.ts";
import * as IdAllocator from "@goat/provider-core/server/IdAllocator";
import * as ProviderAdapter from "@goat/provider-core/server/ProviderAdapter";
import * as ProviderEventIngestor from "./ProviderEventIngestor.ts";
import * as StreamingCheckpointCoordinator from "./StreamingCheckpointCoordinator.ts";
import type { ProjectionStoreV2Error } from "./ProjectionStore.ts";
import {
  knownProviderFailureMessage,
  makeProviderFailure,
  makeProviderFailureTurnItem,
} from "@goat/provider-core/server/failure";
import * as RunFinalizationService from "./RunFinalizationService.ts";
import {
  makeInterruptResultTurnItem,
  providerProcessExitCause,
  terminalTerminationCause,
  terminalRunNoticeEvents,
} from "./runTerminationCause.ts";
import { makeCloudResultEvents } from "./CloudResultEvents.ts";
import * as TurnItemPositionStore from "./TurnItemPositionStore.ts";
import * as ThreadCommandExecutor from "./ThreadCommandExecutor.ts";
import { userFacingDatabaseErrorMessage } from "./UserFacingErrors.ts";

type ProviderTerminalEvent = Extract<
  ProviderAdapter.ProviderAdapterV2Event,
  { readonly type: "turn.terminal" }
>;

function isSettledSubagentStatus(status: OrchestrationV2Subagent["status"]): boolean {
  return !isOrchestrationV2WorkActive(status);
}

/** A provider-native subagent's turns arrive on its parent's run, but the parent agent started them. */
const MAX_PENDING_CHILD_SNAPSHOTS = 256;

const NATIVE_SUBAGENT_TURN_ORIGIN: ProviderEventIngestor.ProviderTurnOrigin = {
  createdBy: "agent",
  creationSource: "provider",
  scheduled: false,
  subagent: true,
};

function childTurnsContinue(terminal: ProviderTerminalEvent): boolean {
  return terminal.status === "failed" && terminal.childTurnsContinue === true;
}

/** Launching runs still ingest running subagents; taking them over would duplicate events. */
export function canRouteRelatedSubagent(status: OrchestrationV2Subagent["status"]): boolean {
  return status === "completed";
}

export function canRouteNativeSubagent(
  subagent: Pick<OrchestrationV2Subagent, "origin" | "status">,
): boolean {
  return subagent.origin === "provider_native" && canRouteRelatedSubagent(subagent.status);
}

function finalProviderThreadStatus(
  disposition: ProviderTerminalEvent["threadDisposition"],
): OrchestrationV2ProviderThread["status"] {
  return disposition === "broken" ? "error" : "idle";
}

export class RunExecutionStartError extends Schema.TaggedError<RunExecutionStartError>()(
  "RunExecutionStartError",
  {
    commandId: CommandId,
    runId: Schema.String,
    cause: Schema.optional(Schema.Defect()),
  },
) {
  override get message(): string {
    return `Failed to start orchestration V2 run execution ${this.runId}.`;
  }
}

export class RunExecutionIngestError extends Schema.TaggedError<RunExecutionIngestError>()(
  "RunExecutionIngestError",
  {
    runId: Schema.String,
    cause: Schema.optional(Schema.Defect()),
  },
) {
  override get message(): string {
    return `Failed while ingesting orchestration V2 run execution ${this.runId}.`;
  }
}
const isRunExecutionIngestError = Schema.is(RunExecutionIngestError);
const isProviderEventStreamError = Schema.is(ProviderAdapter.ProviderAdapterEventStreamError);

export const RunExecutionServiceV2Error = Schema.Union([
  RunExecutionStartError,
  RunExecutionIngestError,
]);
export type RunExecutionServiceV2Error = typeof RunExecutionServiceV2Error.Type;

/** L2 consumes this at provider prepare/reuse, before issuing credentials or snapshots. */
/** Everything prepare reads from the run: its memory ceiling and its capability chips. */
export const runPrepareInput = (
  input: Parameters<typeof runMemoryPrepareInput>[0] & Parameters<typeof runTurnPrepareInput>[0],
) => ({ ...runMemoryPrepareInput(input), ...runTurnPrepareInput(input) });

export interface RunExecutionServiceV2StartRootRunInput extends ProviderAdapter.TurnMemoryHooks {
  readonly cloudSource?: import("@goat/contracts").OrchestrationV2CloudTask["source"];
  readonly reattach?: boolean;
  readonly resume?: boolean;
  readonly cloudLaunchSource?: ProviderAdapter.ProviderAdapterV2CloudLaunchSource;
  readonly commandId: CommandId;
  readonly appThread: OrchestrationV2AppThread;
  readonly providerSessionId: ProviderSessionId;
  readonly session: ProviderAdapter.ProviderAdapterV2SessionRuntime;
  readonly run: OrchestrationV2Run;
  readonly rootNode: OrchestrationV2ExecutionNode;
  readonly checkpointScope: OrchestrationV2CheckpointScope | null;
  readonly baseline?: Effect.Effect<void>;
  readonly providerThread: OrchestrationV2ProviderThread;
  readonly attempt: OrchestrationV2RunAttempt;
  readonly attemptId: RunAttemptId;
  readonly providerTurnOrdinal: number;
  readonly nativeThreadHasTurns?: boolean;
  readonly loadInheritedBackgroundTurnItems?: () => Effect.Effect<
    ReadonlyArray<InheritedBackgroundTurnItemRoute>,
    unknown
  >;
  readonly relatedThreadIds?: ReadonlyArray<ThreadId>;
  readonly relatedProviderThreadIds?: ReadonlyArray<ProviderThreadId>;
  readonly shouldStartProviderTurn?: () => Effect.Effect<boolean, ProjectionStoreV2Error>;
  readonly providerInputRefusal?: Effect.Effect<OrchestrationV2ProviderFailure | undefined>;
  readonly shouldFinalizeRun?: () => Effect.Effect<boolean, ProjectionStoreV2Error>;
  readonly hasUnpairedRunInterruptRequest?: () => Effect.Effect<boolean, never>;
  readonly hasWorkspaceMoved?: () => Effect.Effect<boolean, ProjectionStoreV2Error>;
  readonly loadRunInterruptReason?: () => Effect.Effect<string | undefined, never>;
  readonly loadUnsettledWork?: (
    threadId: ThreadId,
    nodeIds: ReadonlyArray<NodeId>,
  ) => Effect.Effect<UnsettledWork, ProjectionStoreV2Error>;
  readonly message: ProviderAdapter.ProviderAdapterV2TurnMessage;
  readonly modelSelection: ModelSelection;
  readonly runtimePolicy: ProviderAdapter.ProviderAdapterV2RuntimePolicy;
}

export interface RunExecutionServiceV2Shape {
  readonly forkBaseline: (input: RunBaselineInput) => Effect.Effect<Effect.Effect<void>>;
  readonly startRootRun: (
    input: RunExecutionServiceV2StartRootRunInput,
  ) => Effect.Effect<void, RunExecutionServiceV2Error>;
}

export class RunExecutionServiceV2 extends Context.Service<
  RunExecutionServiceV2,
  RunExecutionServiceV2Shape
>()("goat/orchestration-v2/RunExecutionService/RunExecutionServiceV2") {}

export const layer: Layer.Layer<
  RunExecutionServiceV2,
  never,
  | CheckpointService.CheckpointServiceV2
  | EventSink.EventSinkV2
  | IdAllocator.IdAllocatorV2
  | ProviderEventIngestor.ProviderEventIngestorV2
  | ServerSettings.ServerSettingsService
  | McpAppModelContext.McpAppModelContext
  | RemoteReportInbox.RemoteReportInbox
  | PreviewAgentActivity.PreviewAgentActivity
  | TurnItemPositionStore.TurnItemPositionStoreV2
  | ThreadCommandExecutor.ThreadCommandExecutor
> = Layer.effect(
  RunExecutionServiceV2,
  Effect.gen(function* () {
    const agentScope = yield* AgentScope;
    const scope = yield* Effect.scope;
    const checkpointService = yield* CheckpointService.CheckpointServiceV2;
    const eventSink = yield* EventSink.EventSinkV2;
    const idAllocator = yield* IdAllocator.IdAllocatorV2;
    const providerEventIngestor = yield* SessionReceiptHold.wrap();
    const serverSettings = yield* ServerSettings.ServerSettingsService;
    const mcpAppModelContext = yield* McpAppModelContext.McpAppModelContext;
    const remoteReportInbox = yield* RemoteReportInbox.RemoteReportInbox;
    const previewAgentActivity = yield* PreviewAgentActivity.PreviewAgentActivity;
    const turnItemPositions = yield* TurnItemPositionStore.TurnItemPositionStoreV2;
    const threadCommands = yield* ThreadCommandExecutor.ThreadCommandExecutor;
    const finalizationObserver = yield* RunFinalizationService.RunFinalizationObserver;
    const cloudObservers = yield* Ref.make<ReadonlySet<RunId>>(new Set());

    const writeFinalRunEvents = Effect.fn("RunExecutionService.writeFinalRunEvents")(
      function* (input: {
        readonly run: OrchestrationV2Run;
        readonly rootNode: OrchestrationV2ExecutionNode;
        readonly checkpointScope: OrchestrationV2CheckpointScope | null;
        readonly providerThread: OrchestrationV2ProviderThread;
        readonly attempt: OrchestrationV2RunAttempt;
        readonly shouldFinalizeRun?: () => Effect.Effect<boolean, ProjectionStoreV2Error>;
        readonly hasUnpairedRunInterruptRequest?: () => Effect.Effect<boolean, never>;
        readonly loadRunInterruptReason?: () => Effect.Effect<string | undefined, never>;
        readonly openRunOwnedSubagents?: OpenRunOwnedSubagentProjection;
        readonly openRunOwnedSubagentsTerminal?: ProviderTerminalEvent;
        // Root turn snapshot written with the run when GOAT ends the run itself.
        readonly abandonedProviderTurn?: OrchestrationV2ProviderTurn;
        readonly lostToolCalls?: ReadonlyArray<OrchestrationV2TurnItem>;
        readonly terminal: ProviderTerminalEvent;
        readonly terminationCause?: OrchestrationV2RunTerminationCause["kind"];
        readonly completedAt?: DateTime.Utc;
        readonly failureItemPersisted: boolean;
        /** A reported terminal preserves the adapter's acknowledged task state. */
        readonly providerReportedTerminal?: true;
        readonly refreshAfterTurn: Effect.Effect<void>;
        /**
         * A start can fail after the provider already reported this turn. The
         * row would otherwise stay `running` (#552).
         */
        readonly liveProviderTurn?: OrchestrationV2ProviderTurn;
        readonly writeIfRunCurrent?: {
          readonly activeAttemptId: RunAttemptId;
          readonly expectedStatus: OrchestrationV2Run["status"];
          readonly unlessInterruptRequested?: boolean;
        };
      }) {
        const completedAt = input.completedAt ?? (yield* DateTime.now);
        const finalizedAttempt: OrchestrationV2RunAttempt | null = {
          ...input.attempt,
          status: input.terminal.status,
          completedAt,
        };
        const shouldFinalizeRun =
          input.shouldFinalizeRun === undefined ? true : yield* input.shouldFinalizeRun();
        if (!shouldFinalizeRun) {
          if (input.terminal.status === "interrupted") {
            const hasUnpairedRequest =
              input.hasUnpairedRunInterruptRequest === undefined
                ? false
                : yield* input.hasUnpairedRunInterruptRequest();
            if (hasUnpairedRequest) {
              const reason =
                input.loadRunInterruptReason === undefined
                  ? undefined
                  : yield* input.loadRunInterruptReason();
              yield* eventSink.writeWithEffects({
                effects: [],
                events: [
                  {
                    id: yield* idAllocator.allocate.event({ threadId: input.run.threadId }),
                    type: "turn-item.updated" as const,
                    threadId: input.run.threadId,
                    runId: input.run.id,
                    nodeId: input.rootNode.id,
                    providerInstanceId: input.run.providerInstanceId,
                    occurredAt: completedAt,
                    payload: makeInterruptResultTurnItem({
                      idAllocator,
                      run: input.run,
                      rootNode: input.rootNode,
                      providerThread: input.providerThread,
                      reason,
                      completedAt,
                    }),
                  },
                ],
              });
              yield* input.refreshAfterTurn;
            }
          }
          return false;
        }
        const allocateEventId = () => idAllocator.allocate.event({ threadId: input.run.threadId });
        const reason =
          input.terminal.status === "interrupted" || input.terminal.status === "cancelled"
            ? ((input.loadRunInterruptReason === undefined
                ? undefined
                : yield* input.loadRunInterruptReason()) ?? input.terminal.reason)
            : undefined;
        const terminationCause: OrchestrationV2RunTerminationCause | undefined =
          terminalTerminationCause(
            input.terminal,
            reason,
            input.terminationCause,
            USER_STOP_REASON,
          );
        const open = input.openRunOwnedSubagents ?? emptyOpenRunOwnedSubagentProjection();
        const hasOpenSubagentProjection =
          open.subagents.size > 0 ||
          open.turnItems.size > 0 ||
          open.childTurnItems.size > 0 ||
          open.nodes.size > 0;
        const subagentTerminal = input.openRunOwnedSubagentsTerminal ?? input.terminal;
        const cascadedSubagentEvents =
          isRunOwnedSubagentTerminalStatus(subagentTerminal.status) &&
          !childTurnsContinue(subagentTerminal) &&
          hasOpenSubagentProjection
            ? yield* cascadeTerminalizeRunOwnedSubagents({
                run: input.run,
                open,
                status: subagentTerminal.status,
                completedAt,
                allocateEventId,
              })
            : [];
        const persistedStatus =
          input.terminal.status === "completed" && input.checkpointScope !== null
            ? "waiting"
            : input.terminal.status;
        // Completion cohorts are advanced by Orchestrator while a provider
        // turn is in flight. Do not replay the run snapshot captured at start
        // over a newer acknowledgement, successor, or Stop barrier.
        const { delegatedCompletion: _delegatedCompletion, ...runWithoutDelegatedCompletion } =
          input.run;
        const finalizedRun: OrchestrationV2Run = {
          ...runWithoutDelegatedCompletion,
          checkpointId: input.checkpointScope === null ? null : input.run.checkpointId,
          status: persistedStatus,
          ...(persistedStatus === "waiting" || terminationCause === undefined
            ? {}
            : { terminationCause }),
          completedAt: persistedStatus === "waiting" ? null : completedAt,
        };
        const finalizedRootNode: OrchestrationV2ExecutionNode = {
          ...input.rootNode,
          status: persistedStatus,
          completedAt: persistedStatus === "waiting" ? null : completedAt,
          checkpointScopeId: input.checkpointScope?.id ?? null,
        };
        const task = input.providerThread.cloudTask;
        const uncertainTask =
          input.terminal.status === "failed" &&
          !(
            input.providerReportedTerminal === true &&
            input.terminal.failure.code === CLOUD_DELIVERY_REJECTED_CODE &&
            task?.status === "running" &&
            input.providerThread.nativeThreadRef !== null
          ) &&
          task !== undefined &&
          (task.status === "running" || task.status === "submitting")
            ? {
                ...task,
                status: "unknown" as const,
                error:
                  "Cloud tracking was interrupted. Open the task link; remote work may continue.",
                updatedAt: DateTime.formatIso(completedAt),
              }
            : task;
        const finalizedProviderThread: OrchestrationV2ProviderThread = {
          ...input.providerThread,
          ...(uncertainTask === undefined ? {} : { cloudTask: uncertainTask }),
          status: finalProviderThreadStatus(input.terminal.threadDisposition),
          updatedAt: completedAt,
        };
        const runEventId = yield* allocateEventId();
        const nodeEventId = yield* allocateEventId();
        const providerThreadEventId = yield* allocateEventId();
        const checkpointCaptureCommandId = CommandId.make(
          `command:effect:checkpoint.capture:${input.run.id}`,
        );
        const cloudResultEvents =
          finalizedProviderThread.cloudTask === undefined
            ? []
            : yield* makeCloudResultEvents({
                run: input.run,
                nodeId: input.rootNode.id,
                providerThreadId: input.providerThread.id,
                providerTurnId: input.terminal.providerTurnId,
                text: cloudTaskResultText(finalizedProviderThread.cloudTask, input.terminal),
                completedAt,
                allocateEventId,
              });
        // Stopped runs capture too: their checkpoint is the rollback point for
        // the next message. The capture is enqueued with these terminal events,
        // ahead of any later run's start on this thread's effect lane.
        const finalization = {
          effects:
            input.checkpointScope !== null &&
            (input.terminal.status === "completed" ||
              input.terminal.status === "interrupted" ||
              input.terminal.status === "cancelled")
              ? [
                  {
                    id: `effect:checkpoint.capture:${input.run.id}`,
                    commandId: checkpointCaptureCommandId,
                    threadId: input.run.threadId,
                    request: {
                      type: "checkpoint.capture" as const,
                      runId: input.run.id,
                      scopeId: input.checkpointScope.id,
                    },
                  },
                ]
              : [],
          events: [
            ...cloudResultEvents,
            ...cascadedSubagentEvents,
            ...(yield* interruptLostToolCalls({
              run: input.run,
              toolCalls: input.lostToolCalls ?? [],
              completedAt,
              allocateEventId,
            })),
            ...(input.abandonedProviderTurn === undefined
              ? []
              : [
                  {
                    id: yield* allocateEventId(),
                    type: "provider-turn.updated" as const,
                    threadId: input.run.threadId,
                    runId: input.run.id,
                    nodeId: input.rootNode.id,
                    providerInstanceId: input.run.providerInstanceId,
                    occurredAt: completedAt,
                    payload: input.abandonedProviderTurn,
                  },
                ]),
            ...(finalizedAttempt === null
              ? []
              : [
                  {
                    id: yield* allocateEventId(),
                    type: "run-attempt.updated" as const,
                    threadId: input.run.threadId,
                    runId: input.run.id,
                    nodeId: input.rootNode.id,
                    providerInstanceId: input.run.providerInstanceId,
                    occurredAt: completedAt,
                    payload: finalizedAttempt,
                  },
                ]),
            ...(yield* terminalRunNoticeEvents({ ...input, idAllocator, completedAt, reason })),
            ...(input.liveProviderTurn !== undefined &&
            !isTerminalProviderTurnStatus(input.liveProviderTurn.status)
              ? [
                  {
                    id: yield* allocateEventId(),
                    type: "provider-turn.updated" as const,
                    threadId: input.run.threadId,
                    runId: input.run.id,
                    nodeId: input.liveProviderTurn.nodeId,
                    providerInstanceId: input.run.providerInstanceId,
                    occurredAt: completedAt,
                    payload: {
                      ...input.liveProviderTurn,
                      status: input.terminal.status,
                      completedAt,
                    },
                  },
                ]
              : []),
            ...(input.terminal.status === "failed" && !input.failureItemPersisted
              ? [
                  {
                    id: yield* allocateEventId(),
                    type: "turn-item.updated" as const,
                    threadId: input.run.threadId,
                    runId: input.run.id,
                    nodeId: input.rootNode.id,
                    providerInstanceId: input.run.providerInstanceId,
                    occurredAt: completedAt,
                    payload: makeProviderFailureTurnItem({
                      ...(input.terminal.failureItemId === undefined
                        ? {}
                        : { id: input.terminal.failureItemId }),
                      driver: input.terminal.driver,
                      threadId: input.run.threadId,
                      runId: input.run.id,
                      nodeId: input.rootNode.id,
                      providerThreadId: input.terminal.providerThreadId,
                      providerTurnId: input.terminal.providerTurnId,
                      itemOrdinal: input.terminal.failureItemOrdinal,
                      failure: input.terminal.failure,
                      occurredAt: completedAt,
                    }),
                  },
                ]
              : []),
            {
              id: runEventId,
              type: "run.updated",
              threadId: input.run.threadId,
              runId: input.run.id,
              nodeId: input.rootNode.id,
              providerInstanceId: input.run.providerInstanceId,
              occurredAt: completedAt,
              payload: finalizedRun,
            },
            {
              id: nodeEventId,
              type: "node.updated",
              threadId: input.run.threadId,
              runId: input.run.id,
              nodeId: input.rootNode.id,
              providerInstanceId: input.run.providerInstanceId,
              occurredAt: completedAt,
              payload: finalizedRootNode,
            },
            {
              id: providerThreadEventId,
              type: "provider-thread.updated",
              threadId: input.run.threadId,
              providerInstanceId: input.run.providerInstanceId,
              occurredAt: completedAt,
              payload: finalizedProviderThread,
            },
          ],
        } satisfies Parameters<typeof eventSink.writeWithEffects>[0];
        if (input.writeIfRunCurrent !== undefined) {
          const result = yield* eventSink.writeIfRunCurrent({
            threadId: input.run.threadId,
            runId: input.run.id,
            activeAttemptId: input.writeIfRunCurrent.activeAttemptId,
            expectedStatus: input.writeIfRunCurrent.expectedStatus,
            ...(input.writeIfRunCurrent.unlessInterruptRequested === true
              ? {
                  unlessInterruptRequested: {
                    requestId: idAllocator.derive.runSignalTurnItem({
                      runId: input.run.id,
                      signal: "interrupt-request",
                    }),
                    resultId: idAllocator.derive.runSignalTurnItem({
                      runId: input.run.id,
                      signal: "interrupt-result",
                    }),
                  },
                }
              : {}),
            events: finalization.events,
            ...(input.lostToolCalls === undefined
              ? {}
              : { expectedTurnItems: input.lostToolCalls }),
            effects: finalization.effects,
          });
          if (!result.committed) {
            return false;
          }
        } else {
          yield* eventSink.writeWithEffects(finalization);
        }
        yield* input.refreshAfterTurn;
        return true;
      },
    );

    return RunExecutionServiceV2.of({
      forkBaseline: (input) =>
        captureRunBaseline(checkpointService, input).pipe(
          Effect.forkChild({ startImmediately: true }),
          Effect.map(Fiber.join),
        ),
      startRootRun: Effect.fn("RunExecutionService.startRootRun")(function* (input) {
        const cloud =
          input.cloudSource !== undefined || input.providerThread.cloudTask !== undefined;
        if (cloud && (yield* Ref.get(cloudObservers)).has(input.run.id)) return;
        const rootTurnOrigin: ProviderEventIngestor.ProviderTurnOrigin = {
          createdBy: input.message.createdBy,
          creationSource: input.message.creationSource,
          scheduled: input.message.scheduledTaskId !== undefined,
          subagent: input.appThread.lineage.relationshipToParent === "subagent",
        };
        // Startup failure and stream shutdown can report the same attempt.
        const refreshAfterTurn = yield* Effect.cached(
          (cloud
            ? Effect.void
            : finalizationObserver.refreshAfterTurn(input.appThread.projectId)
          ).pipe(
            Effect.catchCause((cause) =>
              Effect.logWarning("failed to refresh pull requests after run termination", {
                threadId: input.run.threadId,
                runId: input.run.id,
                cause,
              }),
            ),
          ),
        );
        const failedProviderTurnId =
          input.attempt.providerTurnId ??
          idAllocator.derive.providerTurn({
            driver: input.providerThread.driver,
            nativeTurnId: `failed:${input.attempt.id}`,
          });
        const makeFailedTerminalEvent = (
          failure: OrchestrationV2ProviderFailure,
          failureItemOrdinal: number,
        ): ProviderTerminalEvent => ({
          type: "turn.terminal",
          driver: input.providerThread.driver,
          providerThreadId: input.providerThread.id,
          providerTurnId: failedProviderTurnId,
          runOrdinal: input.run.ordinal,
          failureItemOrdinal,
          status: "failed",
          failure,
          threadDisposition: "reusable",
        });
        const responseStreamingMode = yield* Effect.gen(function* () {
          const responseStreamingMode = yield* serverSettings.getSettings.pipe(
            Effect.map(
              (settings) =>
                resolveProjectSettings(settings, input.appThread.projectId).settings
                  .responseStreamingMode,
            ),
          );
          yield* input.baseline ?? captureRunBaseline(checkpointService, input);
          if (
            input.shouldStartProviderTurn !== undefined &&
            !(yield* input.shouldStartProviderTurn())
          ) {
            return null;
          }
          return responseStreamingMode;
        }).pipe(
          Effect.catchCause((cause) =>
            Effect.gen(function* () {
              if (Cause.hasInterruptsOnly(cause)) {
                return yield* Effect.failCause(cause);
              }
              yield* Effect.logError("orchestration V2 run preparation failed", {
                runId: input.run.id,
                cause,
              });
              yield* writeFinalRunEvents({
                run: input.run,
                rootNode: input.rootNode,
                checkpointScope: input.checkpointScope,
                providerThread: input.providerThread,
                attempt: input.attempt,
                terminal: makeFailedTerminalEvent(
                  makeProviderFailure({
                    cause: Cause.squash(cause),
                    message: "Run preparation failed.",
                    class: "unknown",
                  }),
                  input.providerTurnOrdinal * 100 + 1,
                ),
                failureItemPersisted: false,
                refreshAfterTurn,
                writeIfRunCurrent: {
                  activeAttemptId: input.attemptId,
                  expectedStatus: "running",
                },
              });
              return null;
            }),
          ),
          Effect.mapError(
            (cause) =>
              new RunExecutionStartError({
                commandId: input.commandId,
                runId: input.run.id,
                cause,
              }),
          ),
        );
        if (responseStreamingMode === null) {
          return;
        }
        if (cloud) {
          const claimed = yield* Ref.modify(cloudObservers, (current) =>
            current.has(input.run.id)
              ? ([false, current] as const)
              : ([true, new Set([...current, input.run.id])] as const),
          );
          if (!claimed) return;
        }
        const terminalEvent = yield* Ref.make<ProviderTerminalEvent | null>(null);
        const latestTurnItemOrdinal = yield* Ref.make(input.providerTurnOrdinal * 100);
        const latestProviderThread = yield* Ref.make(input.providerThread);
        const cloudRunSubscriptionClosed = yield* Deferred.make<void>();
        const latestRootProviderTurn = yield* Ref.make<OrchestrationV2ProviderTurn | null>(null);
        const routeIdentity: ProviderEventRouteIdentity = {
          threadId: input.run.threadId,
          runId: input.run.id,
          attemptId: input.attempt.id,
          providerThreadId: input.providerThread.id,
        };
        const eventSubscription =
          input.session.subscribeEvents === undefined
            ? { events: input.session.events, close: Effect.void }
            : yield* input.session.subscribeEvents.pipe(
                Effect.onError(() =>
                  cloud
                    ? Ref.update(cloudObservers, (current) => {
                        const next = new Set(current);
                        next.delete(input.run.id);
                        return next;
                      })
                    : Effect.void,
                ),
              );
        const inheritedBackgroundTurnItems = yield* (
          input.loadInheritedBackgroundTurnItems?.() ?? Effect.succeed([])
        ).pipe(
          Effect.onError(() =>
            eventSubscription.close.pipe(
              Effect.andThen(
                cloud
                  ? Ref.update(cloudObservers, (current) => {
                      const next = new Set(current);
                      next.delete(input.run.id);
                      return next;
                    })
                  : Effect.void,
              ),
            ),
          ),
          Effect.mapError(
            (cause) =>
              new RunExecutionStartError({
                commandId: input.commandId,
                runId: input.run.id,
                cause,
              }),
          ),
        );
        const inheritedBackgroundTurnItemsById = new Map(
          inheritedBackgroundTurnItems.map((item) => [item.id, item.runId]),
        );
        const eventRouting = yield* Ref.make<ProviderEventRoutingState>(
          makeProviderEventRoutingState({
            identity: routeIdentity,
            inheritedBackgroundTurnItems,
            providerTurnId: input.attempt.providerTurnId,
            ...(input.relatedThreadIds === undefined
              ? {}
              : { relatedThreadIds: input.relatedThreadIds }),
            ...(input.relatedProviderThreadIds === undefined
              ? {}
              : { relatedProviderThreadIds: input.relatedProviderThreadIds }),
          }),
        );
        const rootTerminalSeen = yield* Ref.make(false);
        // The root turn the provider reported as live for this attempt.
        const liveRootProviderTurn = yield* Ref.make<OrchestrationV2ProviderTurn | null>(null);
        const rootRunFinalized = yield* Ref.make(false);
        const providerThreadOwnerLost = yield* Ref.make(false);
        const pendingBackgroundProviderTurns = new Set<ProviderTurnId>();
        const activeChildProviderTurns = yield* Ref.make<ReadonlySet<ProviderTurnId>>(new Set());
        const activeChildSubagents = yield* Ref.make<ReadonlyMap<NodeId, ThreadId>>(new Map());
        const activeBackgroundTurnItems = yield* Ref.make<
          ReadonlySet<OrchestrationV2TurnItem["id"]>
        >(new Set(inheritedBackgroundTurnItemsById.keys()));
        const openRunOwnedSubagents = yield* Ref.make(emptyOpenRunOwnedSubagentProjection());
        const openRootToolCalls = activeBackgroundTurnItems;
        const { loadLostRootToolCalls, endWorkLostAfterRootRun } = makeLostProviderWork(
          input,
          openRunOwnedSubagents,
          openRootToolCalls,
          eventSink,
          idAllocator,
        );
        let rootTurnOwnershipChecked = false;
        const workspaceHandedOff = Effect.suspend(() =>
          input.shouldFinalizeRun === undefined || input.hasWorkspaceMoved === undefined
            ? Effect.succeed(false)
            : input
                .hasWorkspaceMoved()
                .pipe(
                  Effect.mapError(
                    (cause) => new RunExecutionIngestError({ runId: input.run.id, cause }),
                  ),
                ),
        );
        const finalizeRootRun = Effect.fn("RunExecutionService.finalizeRootRun")(function* (
          terminal: ProviderTerminalEvent,
          abandonedProviderTurn?: OrchestrationV2ProviderTurn,
        ) {
          if (yield* Ref.get(rootRunFinalized)) {
            return;
          }
          const providerThread = yield* Ref.get(latestProviderThread);
          const openSubagents = yield* Ref.get(openRunOwnedSubagents);
          const liveProviderTurn = yield* Ref.get(liveRootProviderTurn);
          const writeTerminal = (settledTerminal: ProviderTerminalEvent) =>
            writeFinalRunEvents({
              run: input.run,
              rootNode: input.rootNode,
              checkpointScope: input.checkpointScope,
              providerThread,
              attempt: input.attempt,
              ...(liveProviderTurn === null ? {} : { liveProviderTurn }),
              ...(input.shouldFinalizeRun === undefined
                ? {}
                : {
                    shouldFinalizeRun: input.shouldFinalizeRun,
                    // Stop may commit between the ownership read and this
                    // terminal write. Gate the events and checkpoint together.
                    writeIfRunCurrent: {
                      activeAttemptId: input.attempt.id,
                      expectedStatus: "running" as const,
                      unlessInterruptRequested: settledTerminal !== terminal,
                    },
                  }),
              ...(input.hasUnpairedRunInterruptRequest === undefined
                ? {}
                : {
                    hasUnpairedRunInterruptRequest: input.hasUnpairedRunInterruptRequest,
                  }),
              ...(input.loadRunInterruptReason === undefined
                ? {}
                : { loadRunInterruptReason: input.loadRunInterruptReason }),
              openRunOwnedSubagents: openSubagents,
              openRunOwnedSubagentsTerminal: terminal,
              ...(abandonedProviderTurn === undefined ? {} : { abandonedProviderTurn }),
              terminal: settledTerminal,
              providerReportedTerminal: true,
              failureItemPersisted: settledTerminal.status === "failed",
              refreshAfterTurn,
            }).pipe(
              Effect.mapError(
                (cause) => new RunExecutionIngestError({ runId: input.run.id, cause }),
              ),
            );
          const handedOff = terminal.status === "interrupted" && (yield* workspaceHandedOff);
          if (!handedOff || !(yield* writeTerminal({ ...terminal, status: "completed" }))) {
            yield* writeTerminal(terminal);
          }
          if (isRunOwnedSubagentTerminalStatus(terminal.status) && !childTurnsContinue(terminal)) {
            yield* Ref.set(openRunOwnedSubagents, emptyOpenRunOwnedSubagentProjection());
          }
          yield* Ref.set(rootRunFinalized, true);
        });
        // Runs for every provider event, including streamed text updates; avoid a per-event span.
        const trackChildLifecycle = Effect.fnUntraced(function* (
          event: ProviderAdapter.ProviderAdapterV2Event,
          deliverable: boolean,
        ) {
          const routing = yield* Ref.get(eventRouting);
          if (event.type === "provider_turn.updated") {
            const isRoot =
              event.providerTurn.runAttemptId === input.attempt.id ||
              event.providerTurn.id === routing.rootProviderTurnId;
            if (!isRoot) {
              yield* Ref.update(activeChildProviderTurns, (current) => {
                const next = new Set(current);
                if (isTerminalProviderTurnStatus(event.providerTurn.status)) {
                  next.delete(event.providerTurn.id);
                } else {
                  next.add(event.providerTurn.id);
                }
                return next;
              });
            }
          }
          if (event.type === "subagent.updated") {
            const belongsToRootRun = event.subagent.runId === input.run.id;
            const belongsToOwnedChildThread =
              event.subagent.threadId !== input.run.threadId &&
              routing.ownedThreadIds.has(event.subagent.threadId);
            if (belongsToRootRun || belongsToOwnedChildThread) {
              yield* Ref.update(activeChildSubagents, (current) => {
                const next = new Map(current);
                if (isSettledSubagentStatus(event.subagent.status)) {
                  next.delete(event.subagent.id);
                } else {
                  next.set(event.subagent.id, event.subagent.threadId);
                }
                return next;
              });
            }
            // Preserve childThreadId linkage for the root-run lifetime even after the subagent
            // row terminalizes, so open child-thread nodes can still be proven linked on a
            // later root interrupt. A provider records nested native subagents on the child
            // thread, runless; they die with this run too.
            if (
              belongsToRootRun ||
              (belongsToOwnedChildThread &&
                event.subagent.runId === null &&
                event.subagent.origin === "provider_native")
            ) {
              yield* Ref.update(openRunOwnedSubagents, (current) => {
                const withLink = withLinkedChildThreadId(current, event.subagent.childThreadId);
                const subagents = new Map(withLink.subagents);
                if (isSettledSubagentStatus(event.subagent.status)) {
                  subagents.delete(event.subagent.id);
                } else {
                  subagents.set(event.subagent.id, event.subagent);
                }
                return { ...withLink, subagents };
              });
            }
          }
          if (event.type === "node.updated") {
            const belongsToRootSubagent =
              event.node.kind === "subagent" && event.node.runId === input.run.id;
            const belongsToOwnedChildThread =
              event.node.threadId !== input.run.threadId &&
              routing.ownedThreadIds.has(event.node.threadId);
            if (
              !belongsToRootSubagent &&
              !(
                belongsToOwnedChildThread &&
                (event.node.runId === null || event.node.runId === input.run.id)
              )
            ) {
              return;
            }
            yield* Ref.update(openRunOwnedSubagents, (current) => {
              const nodes = new Map(current.nodes);
              if (isOpenExecutionNodeStatus(event.node.status)) {
                nodes.set(event.node.id, event.node);
              } else {
                nodes.delete(event.node.id);
              }
              return { ...current, nodes };
            });
          }
          if (event.type === "turn_item.updated") {
            const belongsToRootRun = event.turnItem.runId === input.run.id;
            const belongsToOwnedChildThread =
              event.turnItem.threadId !== input.run.threadId &&
              routing.ownedThreadIds.has(event.turnItem.threadId);
            const belongsToInheritedBackgroundItem =
              event.turnItem.threadId === input.run.threadId &&
              event.turnItem.runId !== null &&
              inheritedBackgroundTurnItemsById.get(event.turnItem.id) === event.turnItem.runId;
            if (
              backgroundCapableTurnItemTypes.has(event.turnItem.type) &&
              (belongsToRootRun || belongsToOwnedChildThread || belongsToInheritedBackgroundItem)
            ) {
              yield* Ref.update(activeBackgroundTurnItems, (current) => {
                const next = new Set(current);
                if (isSettledTurnItemStatus(event.turnItem.status)) {
                  next.delete(event.turnItem.id);
                } else {
                  next.add(event.turnItem.id);
                }
                return next;
              });
            }
            if (
              belongsToOwnedChildThread &&
              (event.turnItem.runId === null || belongsToRootRun) &&
              deliverable
            ) {
              yield* Ref.update(openRunOwnedSubagents, (current) => {
                const childTurnItems = new Map(current.childTurnItems);
                if (isSettledTurnItemStatus(event.turnItem.status)) {
                  childTurnItems.delete(event.turnItem.id);
                } else {
                  childTurnItems.set(event.turnItem.id, event.turnItem);
                }
                return { ...current, childTurnItems };
              });
            }
            if (belongsToRootRun && event.turnItem.type === "subagent") {
              const subagentItem = event.turnItem;
              yield* Ref.update(openRunOwnedSubagents, (current) => {
                const withLink = withLinkedChildThreadId(current, subagentItem.childThreadId);
                const turnItems = new Map(withLink.turnItems);
                if (isSettledTurnItemStatus(subagentItem.status)) {
                  turnItems.delete(subagentItem.subagentId);
                } else {
                  turnItems.set(subagentItem.subagentId, subagentItem);
                }
                return { ...withLink, turnItems };
              });
            }
          }
        });
        const agentTurnsSettled = Effect.gen(function* () {
          if (!(yield* Ref.get(rootTerminalSeen))) {
            return false;
          }
          const terminal = yield* Ref.get(terminalEvent);
          if (
            terminal !== null &&
            terminal.status !== "completed" &&
            !childTurnsContinue(terminal)
          ) {
            return true;
          }
          if (pendingBackgroundProviderTurns.size > 0) {
            return false;
          }
          const childProviderTurns = yield* Ref.get(activeChildProviderTurns);
          if (childProviderTurns.size > 0) {
            return false;
          }
          const childSubagents = yield* Ref.get(activeChildSubagents);
          return childSubagents.size === 0;
        });
        // The last stored root snapshot's pendingBackgroundWork; adapters that omit it leave it false.
        let rootSnapshotPendingWork = false;
        const childSnapshotDeadlines = new Map<ProviderThreadId, number>();
        const pendingSnapshotHold = makePendingSnapshotHold((at) => idleWake.schedule(at));
        const shouldStopProviderEventIngestion = Effect.gen(function* () {
          if (!(yield* agentTurnsSettled)) {
            return false;
          }
          const terminal = yield* Ref.get(terminalEvent);
          if (
            terminal !== null &&
            terminal.status !== "completed" &&
            !childTurnsContinue(terminal)
          ) {
            if (terminal.status !== "failed" || (yield* Ref.get(providerThreadOwnerLost))) {
              return true;
            }
            if (input.session.hasPendingBackgroundWorkForThread !== undefined) {
              const pending = yield* input.session
                .hasPendingBackgroundWorkForThread(yield* Ref.get(latestProviderThread))
                .pipe(Effect.catchCause(() => Effect.succeed(false)));
              if (pending) return false;
            }
            return !(rootSnapshotPendingWork && (yield* pendingSnapshotHold.holds()));
          }
          // Newly owned items depend on adapters emitting a non-terminal event before the root
          // terminal. Owner loss (a newer run claimed lastRunOrdinal) must not close this stream
          // while these sets are non-empty: turn_item.updated writes are not ownership-gated, so
          // late completions still land.
          const backgroundItems = yield* Ref.get(activeBackgroundTurnItems);
          if (backgroundItems.size > 0) return false;
          if (childSnapshotDeadlines.size > 0) {
            if (pendingSnapshotHold.hasUnprocessedEvents()) return false;
            const now = DateTime.toEpochMillis(yield* DateTime.now);
            let deadline = now;
            for (const [id, expiresAt] of childSnapshotDeadlines) {
              if (expiresAt <= now) childSnapshotDeadlines.delete(id);
              else deadline = Math.max(deadline, expiresAt);
            }
            if (deadline > now) {
              yield* idleWake.schedule(deadline);
              return false;
            }
          }
          if (yield* Ref.get(providerThreadOwnerLost)) {
            return true;
          }
          // Claude background Bash has no turn-item projection. Use only the
          // thread-scoped probe: session-wide pending work (siblings, wake
          // buffers, session subagents) must not pin this root subscription.
          const latestProviderThreadSnapshot = yield* Ref.get(latestProviderThread);
          if (input.session.hasPendingBackgroundWorkForThread !== undefined) {
            const hasPendingWork = yield* input.session
              .hasPendingBackgroundWorkForThread(latestProviderThreadSnapshot)
              .pipe(Effect.catchCause(() => Effect.succeed(false)));
            if (hasPendingWork) {
              return false;
            }
          }
          // The probe runs ahead of events the idle-flush merge pulled but has not processed.
          return !(rootSnapshotPendingWork && (yield* pendingSnapshotHold.holds()));
        });
        const receipt = { receiptLine: isGoatBotSessionThreadId(input.run.threadId) };
        const filterAssistantEvent = makeAssistantStreamingFilter(responseStreamingMode, receipt);
        const idleWake = yield* makeAssistantIdleWake();
        const closeEventSubscription = Effect.andThen(
          providerEventIngestor.close(input.run.id, eventSubscription.close),
          cloud
            ? Ref.update(cloudObservers, (current) => {
                const next = new Set(current);
                next.delete(input.run.id);
                return next;
              })
            : Effect.void,
        ).pipe(
          Effect.ensuring(
            cloud ? Deferred.succeed(cloudRunSubscriptionClosed, undefined) : Effect.void,
          ),
        );
        // Held text writes nothing, so its item would take a position only
        // when finally written, behind every item that began after it.
        const reservedHeldTurnItemIds = new Set<TurnItemId>();
        // Ends once the root turn and the children it drives settle. Background commands such
        // as a dev server keep this consumer alive afterwards and must not pin preview focus.
        const endPreview = yield* previewAgentActivity.begin(input.run.threadId, input.run.id);
        // Per-event routing shares the batch tracing boundary.
        const routeEvent = Effect.fnUntraced(function* (
          event: ProviderAdapter.ProviderAdapterV2Event,
        ) {
          const previous = yield* Ref.get(eventRouting);
          const [accepted, routing] = routeProviderEvent(event, routeIdentity, previous);
          yield* Ref.set(eventRouting, routing);
          if (
            event.type === "subagent.updated" &&
            event.subagent.childThreadId !== null &&
            previous.ownedThreadIds.has(event.subagent.childThreadId) &&
            !routing.ownedThreadIds.has(event.subagent.childThreadId)
          ) {
            const moved = event.subagent;
            const detached = yield* Ref.modify(openRunOwnedSubagents, (current) => {
              const subagentIds = new Set([moved.id]);
              for (const subagent of current.subagents.values()) {
                if (subagent.threadId === moved.childThreadId) subagentIds.add(subagent.id);
              }
              const childTurnItems = new Map(
                [...current.childTurnItems].filter(
                  ([, item]) => item.threadId !== moved.childThreadId,
                ),
              );
              const turnItems = new Map(current.turnItems);
              turnItems.delete(moved.id);
              const detachedItems = new Set(
                [...current.childTurnItems.values(), ...current.turnItems.values()]
                  .filter(
                    (item) => item.threadId === moved.childThreadId || item.nodeId === moved.id,
                  )
                  .map((item) => item.id),
              );
              return [
                { itemIds: detachedItems, subagentIds },
                {
                  subagents: new Map([...current.subagents].filter(([id]) => !subagentIds.has(id))),
                  turnItems,
                  childTurnItems,
                  nodes: new Map(
                    [...current.nodes].filter(
                      ([id, node]) => id !== moved.id && node.threadId !== moved.childThreadId,
                    ),
                  ),
                  linkedChildThreadIds: new Set(
                    [...current.linkedChildThreadIds].filter((id) => id !== moved.childThreadId),
                  ),
                },
              ];
            });
            yield* Ref.update(
              activeChildSubagents,
              (current) =>
                new Map(
                  [...current].filter(
                    ([id, threadId]) =>
                      !detached.subagentIds.has(id) && threadId !== moved.childThreadId,
                  ),
                ),
            );
            yield* Ref.update(
              activeChildProviderTurns,
              (current) => new Set([...current].filter((id) => routing.ownedProviderTurns.has(id))),
            );
            for (const id of pendingBackgroundProviderTurns) {
              if (!routing.ownedProviderTurns.has(id)) {
                pendingBackgroundProviderTurns.delete(id);
              }
            }
            for (const id of childSnapshotDeadlines.keys()) {
              if (!routing.ownedProviderThreadIds.has(id)) childSnapshotDeadlines.delete(id);
            }
            yield* Ref.update(
              activeBackgroundTurnItems,
              (current) => new Set([...current].filter((id) => !detached.itemIds.has(id))),
            );
          }
          return { event, accepted };
        });
        // Per-event normalization shares the batch tracing boundary.
        const ingestEvent = Effect.fnUntraced(function* ({
          event,
          accepted,
          idle = false,
        }: {
          event: ProviderAdapter.ProviderAdapterV2Event;
          accepted: boolean;
          idle?: boolean;
        }) {
          if (!accepted) return;
          if (
            event.type === "provider_turn.updated" &&
            event.providerTurn.runAttemptId === input.attempt.id &&
            event.providerTurn.providerThreadId === input.providerThread.id
          ) {
            yield* Ref.set(latestRootProviderTurn, event.providerTurn);
          }
          let storedEventCount = 0;
          const recoveredEvent =
            input.reattach === true &&
            event.type === "provider_turn.updated" &&
            event.providerTurn.providerThreadId === input.providerThread.id &&
            event.providerTurn.runAttemptId === input.attempt.id
              ? {
                  ...event,
                  providerTurn: {
                    ...event.providerTurn,
                    startedAt: input.run.startedAt ?? event.providerTurn.startedAt,
                  },
                }
              : event;
          const deliveredEvent = idle
            ? recoveredEvent
            : filterAssistantEvent(recoveredEvent, DateTime.toEpochMillis(yield* DateTime.now));
          if (deliveredEvent) {
            const rootTerminalAlreadySeen = yield* Ref.get(rootTerminalSeen);
            const isRootProviderThreadUpdate =
              event.type === "provider_thread.updated" &&
              event.providerThread.id === input.providerThread.id;
            const ingest = providerEventIngestor.ingestNormalized({
              receiptAttemptId: input.attempt.id,
              analyticsContext: {
                modelSelection: input.modelSelection,
                runtimeMode: input.runtimePolicy.runtimeMode,
                interactionMode: input.runtimePolicy.interactionMode,
                origin:
                  event.type === "provider_turn.updated" &&
                  event.providerTurn.providerThreadId !== input.providerThread.id
                    ? NATIVE_SUBAGENT_TURN_ORIGIN
                    : rootTurnOrigin,
              },
              providerSessionId: input.providerSessionId,
              providerInstanceId: input.run.providerInstanceId,
              threadId: input.run.threadId,
              runId: input.run.id,
              nodeId: input.rootNode.id,
              event: deliveredEvent,
              ...("planUpdateRunId" in deliveredEvent &&
              deliveredEvent.planUpdateRunId !== undefined
                ? {
                    writeIfRunCurrent: {
                      runId: input.run.id,
                      activeAttemptId: input.attempt.id,
                      expectedStatus: "running" as const,
                    },
                  }
                : {}),
              ...(isRootProviderThreadUpdate
                ? rootTerminalAlreadySeen
                  ? {
                      writeIfProviderThreadOwner: {
                        providerThreadId: input.providerThread.id,
                        runId: input.run.id,
                        activeAttemptId: input.attempt.id,
                        expectedLastRunOrdinal: input.run.ordinal,
                      },
                    }
                  : {
                      writeIfRunCurrent: {
                        runId: input.run.id,
                        activeAttemptId: input.attempt.id,
                        expectedStatus: "running" as const,
                      },
                    }
                : {}),
            });
            const startedTurn =
              event.type === "provider_turn.updated" &&
              event.providerTurn.runAttemptId === input.attempt.id &&
              event.providerTurn.providerThreadId === input.providerThread.id &&
              !isTerminalProviderTurnStatus(event.providerTurn.status) &&
              !rootTurnOwnershipChecked
                ? event.providerTurn
                : undefined;
            const interruptStartedTurn =
              startedTurn === undefined
                ? Effect.void
                : Ref.get(latestProviderThread).pipe(
                    Effect.flatMap((providerThread) =>
                      input.session.interruptTurn({
                        providerThread,
                        providerTurnId: startedTurn.id,
                      }),
                    ),
                    Effect.catchCauseIf(
                      (cause) => !Cause.hasInterruptsOnly(cause),
                      (cause) =>
                        Effect.logWarning(
                          "Failed to interrupt provider turn after ownership loss",
                          { runId: input.run.id, cause },
                        ),
                    ),
                  );
            const shouldStartProviderTurn = input.shouldStartProviderTurn;
            let storedEvents;
            if (startedTurn !== undefined && shouldStartProviderTurn !== undefined) {
              rootTurnOwnershipChecked = true;
              const [stored, ownership] = yield* threadCommands.withLock(
                input.run.threadId,
                Effect.gen(function* () {
                  const stored = yield* ingest;
                  return [stored, yield* Effect.exit(shouldStartProviderTurn())] as const;
                }),
              );
              storedEvents = stored;
              if (Exit.isFailure(ownership) || !ownership.value) {
                yield* interruptStartedTurn.pipe(Effect.forkIn(scope, { startImmediately: true }));
              }
              yield* ownership;
            } else {
              storedEvents = yield* ingest;
            }
            storedEventCount = storedEvents.length;
            if (isRootProviderThreadUpdate && rootTerminalAlreadySeen && storedEventCount === 0) {
              yield* Ref.set(providerThreadOwnerLost, true);
            }
          } else if (
            event.type === "turn_item.updated" &&
            (event.turnItem.type === "assistant_message" || event.turnItem.type === "reasoning") &&
            event.turnItem.streaming &&
            !reservedHeldTurnItemIds.has(event.turnItem.id)
          ) {
            yield* turnItemPositions.allocate(
              TurnItemPositionStore.positionRequest(event.turnItem),
            );
            reservedHeldTurnItemIds.add(event.turnItem.id);
          }
          if (event.type === "provider_thread.updated") {
            if (event.providerThread.id === input.providerThread.id && storedEventCount > 0) {
              yield* Ref.set(latestProviderThread, event.providerThread);
              rootSnapshotPendingWork =
                event.pendingBackgroundWork === true ||
                (event.providerThread.pendingBackgroundTasks?.length ?? 0) > 0;
            } else if (event.providerThread.id !== input.providerThread.id) {
              if (event.pendingBackgroundWork === true) {
                const id = event.providerThread.id;
                childSnapshotDeadlines.delete(id);
                const now = DateTime.toEpochMillis(yield* DateTime.now);
                childSnapshotDeadlines.set(id, now + PENDING_SNAPSHOT_RECHECK_MS);
                if (childSnapshotDeadlines.size > MAX_PENDING_CHILD_SNAPSHOTS) {
                  const oldest = childSnapshotDeadlines.keys().next();
                  if (!oldest.done) childSnapshotDeadlines.delete(oldest.value);
                }
              } else if (event.pendingBackgroundWork === false) {
                childSnapshotDeadlines.delete(event.providerThread.id);
              }
            }
          }
          if (
            event.type === "turn_item.updated" &&
            event.turnItem.providerTurnId === (yield* Ref.get(eventRouting)).rootProviderTurnId
          ) {
            yield* Ref.update(latestTurnItemOrdinal, (current) =>
              Math.max(current, event.turnItem.ordinal),
            );
          }
          if (event.type === "turn.terminal") {
            yield* Ref.set(terminalEvent, event);
            yield* Ref.set(rootTerminalSeen, true);
            yield* finalizeRootRun(event);
          }
          if (
            event.type === "provider_turn.updated" &&
            event.providerTurn.runAttemptId === input.attempt.id
          ) {
            yield* Ref.set(
              liveRootProviderTurn,
              isTerminalProviderTurnStatus(event.providerTurn.status) ? null : event.providerTurn,
            );
          }
          if (event.type === "background_work.updated") {
            if (event.pending) {
              pendingBackgroundProviderTurns.add(event.providerTurnId);
            } else {
              pendingBackgroundProviderTurns.delete(event.providerTurnId);
            }
          }
          yield* trackChildLifecycle(event, deliveredEvent !== null);
          yield* idleWake.schedule(filterAssistantEvent.nextIdleFlushAt());
        });
        const streamingCheckpoints = yield* serverSettings.getSettings.pipe(
          Effect.map((settings) => settings.streamingCheckpoints),
          Effect.mapError((cause) => new RunExecutionIngestError({ runId: input.run.id, cause })),
        );
        const checkpointFailure = yield* Deferred.make<
          void,
          ProviderEventIngestor.ProviderEventPublishError
        >();
        const providerEventFiber = yield* eventSink
          .consumeProviderEvents(
            eventSubscription.events.pipe(
              Stream.tap(() => Effect.sync(pendingSnapshotHold.providerEventPulled)),
              Stream.merge(idleWake.events, { haltStrategy: "left" }),
            ),
            (event) =>
              Effect.gen(function* () {
                if (event.type !== "idle_flush") {
                  pendingSnapshotHold.providerEvent();
                  return yield* ingestEvent(yield* routeEvent(event));
                }
                const now = Math.max(DateTime.toEpochMillis(yield* DateTime.now), event.at);
                idleWake.fired(now);
                for (const held of filterAssistantEvent.takeIdleFlushes(now)) {
                  const threadId =
                    held.type === "message.updated"
                      ? held.message.threadId
                      : held.type === "turn_item.updated"
                        ? held.turnItem.threadId
                        : null;
                  if ((yield* Ref.get(rootRunFinalized)) && threadId === input.run.threadId)
                    continue;
                  const [accepted] = routeProviderEvent(
                    held,
                    routeIdentity,
                    yield* Ref.get(eventRouting),
                  );
                  yield* ingestEvent({ event: held, accepted, idle: true });
                }
                yield* idleWake.schedule(filterAssistantEvent.nextIdleFlushAt());
              }),
            Effect.gen(function* () {
              if (yield* agentTurnsSettled) yield* endPreview;
              return yield* shouldStopProviderEventIngestion;
            }),
            Ref.get(rootTerminalSeen).pipe(Effect.map((seen) => !seen && !streamingCheckpoints)),
          )
          .pipe(
            Effect.provideService(
              StreamingCheckpointCoordinator.StreamingCheckpointOwner,
              streamingCheckpoints ? checkpointFailure : undefined,
            ),
            Effect.raceFirst(Deferred.await(checkpointFailure)),
            Effect.andThen(
              streamingCheckpoints
                ? providerEventIngestor.flushCheckpoints(checkpointFailure)
                : Effect.void,
            ),
            Effect.onError(() =>
              streamingCheckpoints
                ? providerEventIngestor
                    .flushCheckpoints(checkpointFailure)
                    .pipe(Effect.ignoreCause({ log: true }))
                : Effect.void,
            ),
            Effect.ensuring(idleWake.close),
            Effect.mapError((cause) => new RunExecutionIngestError({ runId: input.run.id, cause })),
            Effect.flatMap(() =>
              Effect.gen(function* () {
                const terminal = yield* Ref.get(terminalEvent);
                if (terminal === null) {
                  // A session release interrupts or fails the stream; a clean
                  // end without a terminal means the run would never settle.
                  return yield* new RunExecutionIngestError({
                    runId: input.run.id,
                    cause: new ProviderAdapter.ProviderAdapterEventStreamError({
                      driver: input.providerThread.driver,
                      providerSessionId: input.providerSessionId,
                      raisedByGoat: true,
                      cause: "Provider event stream ended without a root terminal.",
                    }),
                  });
                }
                yield* finalizeRootRun(terminal);
              }),
            ),
            // Server shutdown interrupts the subscription and leaves the run to
            // restart recovery; every other failure fails the run.
            Effect.catchCauseIf(
              (cause) => !Cause.hasInterruptsOnly(cause),
              (cause) =>
                Effect.gen(function* () {
                  const completedAt = yield* DateTime.now;
                  const routing = yield* Ref.get(eventRouting);
                  const rootProviderTurn = yield* Ref.get(latestRootProviderTurn);
                  const squashed = Cause.squash(cause);
                  // An exclusive session closes when its thread detaches, and no terminal
                  // follows. The process is gone, so a handoff settles here with no interrupt.
                  if (
                    isRunExecutionIngestError(squashed) &&
                    isProviderEventStreamError(squashed.cause) &&
                    squashed.cause.detachedThreadId === input.run.threadId &&
                    (yield* workspaceHandedOff.pipe(Effect.orElseSucceed(() => false)))
                  ) {
                    const handedOff = yield* finalizeRootRun(
                      {
                        type: "turn.terminal",
                        driver: input.providerThread.driver,
                        providerThreadId: input.providerThread.id,
                        providerTurnId: routing.rootProviderTurnId ?? failedProviderTurnId,
                        runOrdinal: input.run.ordinal,
                        status: "interrupted",
                        failure: null,
                        threadDisposition: "reusable",
                      },
                      rootProviderTurn === null ||
                        isTerminalProviderTurnStatus(rootProviderTurn.status)
                        ? undefined
                        : { ...rootProviderTurn, status: "interrupted", completedAt },
                    ).pipe(
                      Effect.as(true),
                      Effect.catchCauseIf(
                        (settleCause) => !Cause.hasInterruptsOnly(settleCause),
                        (settleCause) =>
                          Effect.logWarning(
                            "orchestration V2 failed to settle a run after its workspace handoff",
                            { runId: input.run.id, cause: settleCause },
                          ).pipe(Effect.as(false)),
                      ),
                    );
                    if (handedOff) {
                      // Its tool calls, the handoff's own among them, died with that process.
                      yield* endWorkLostAfterRootRun(completedAt);
                      return;
                    }
                  }
                  yield* Effect.logWarning("orchestration V2 provider event ingestion failed", {
                    runId: input.run.id,
                    cause,
                  });
                  const runtimeLost =
                    isRunExecutionIngestError(squashed) &&
                    isProviderEventStreamError(squashed.cause) &&
                    squashed.cause.raisedByGoat !== true &&
                    squashed.cause.detachedThreadId === undefined;
                  if (yield* Ref.get(rootRunFinalized)) {
                    if (runtimeLost) yield* endWorkLostAfterRootRun(completedAt);
                    return;
                  }
                  const providerThread = yield* Ref.get(latestProviderThread);
                  // Stop background work too; the failed consumer cannot persist terminal events.
                  const abandonedProviderTurn =
                    routing.rootProviderTurnId !== null && !routing.rootTurnEnded
                      ? yield* input.session
                          .interruptTurn({
                            providerThread,
                            providerTurnId: routing.rootProviderTurnId,
                            requestRuntimeRestart: true,
                          })
                          .pipe(
                            Effect.as(true),
                            // An adapter whose session scope is closing exits interrupted. That is
                            // its fiber, not this one: Effect never hands a fiber its own interrupt.
                            Effect.catchCause((interruptCause) =>
                              Effect.logWarning(
                                "orchestration V2 failed to interrupt turn after ingestion failure",
                                { runId: input.run.id, cause: interruptCause },
                              ).pipe(Effect.as(false)),
                            ),
                            // A failed interrupt leaves the stored turn running so the next start
                            // retries it. The snapshot is cached before it is published, so it may
                            // not be stored: replay a terminal one as-is.
                            Effect.map((interrupted) =>
                              !interrupted || rootProviderTurn === null
                                ? null
                                : isTerminalProviderTurnStatus(rootProviderTurn.status)
                                  ? rootProviderTurn
                                  : {
                                      ...rootProviderTurn,
                                      status: "interrupted" as const,
                                      completedAt,
                                    },
                            ),
                          )
                      : null;
                  const latestItemOrdinal = yield* Ref.get(latestTurnItemOrdinal);
                  const openSubagents = yield* Ref.get(openRunOwnedSubagents);
                  const lostToolCalls = runtimeLost
                    ? yield* loadLostRootToolCalls.pipe(
                        Effect.catchCauseIf(
                          (loadCause) => !Cause.hasInterruptsOnly(loadCause),
                          (loadCause) =>
                            Effect.logWarning(
                              "orchestration V2 failed to read tool calls lost with the provider runtime",
                              { runId: input.run.id, cause: loadCause },
                            ).pipe(Effect.as([])),
                        ),
                      )
                    : [];
                  let nextRetryWarningAt = completedAt;
                  yield* writeFinalRunEvents({
                    run: input.run,
                    rootNode: input.rootNode,
                    checkpointScope: input.checkpointScope,
                    providerThread,
                    attempt: input.attempt,
                    writeIfRunCurrent: {
                      activeAttemptId: input.attempt.id,
                      expectedStatus: "running",
                    },
                    openRunOwnedSubagents: openSubagents,
                    ...(abandonedProviderTurn === null ? {} : { abandonedProviderTurn }),
                    lostToolCalls,
                    completedAt,
                    terminationCause: providerProcessExitCause(Cause.squash(cause))
                      ? "provider_process_exit"
                      : "provider_error",
                    terminal: makeFailedTerminalEvent(
                      yield* withAgentOom(
                        input.run.threadId,
                        makeProviderFailure({
                          cause: squashed,
                          message:
                            knownProviderFailureMessage(squashed) ??
                            userFacingDatabaseErrorMessage(squashed),
                          class: "unknown",
                        }),
                      ).pipe(Effect.provideService(AgentScope, agentScope)),
                      latestItemOrdinal + 1,
                    ),
                    failureItemPersisted: false,
                    refreshAfterTurn,
                  }).pipe(
                    // Storage failures can be defects; retry both failure channels.
                    Effect.catchCause((writeCause) =>
                      Effect.gen(function* () {
                        if (Cause.hasInterruptsOnly(writeCause)) {
                          return yield* Effect.failCause(writeCause);
                        }
                        const now = yield* DateTime.now;
                        if (DateTime.isGreaterThanOrEqualTo(now, nextRetryWarningAt)) {
                          yield* Effect.logWarning(
                            "orchestration V2 run failure finalization retry",
                            {
                              runId: input.run.id,
                              attemptId: input.attempt.id,
                              cause: writeCause,
                            },
                          );
                          // Persistent storage failures must not flood the same disk.
                          nextRetryWarningAt = DateTime.add(now, { minutes: 10 });
                        }
                        return yield* Effect.fail(writeCause);
                      }),
                    ),
                    Effect.retry({ schedule: repairSchedule }),
                    // Startup may cancel the consumer and fail its own terminal
                    // write. Only service shutdown or the atomic gate ends recovery.
                    Effect.forkIn(scope),
                    Effect.flatMap(Fiber.join),
                  );
                }),
            ),
            Effect.ensuring(endPreview),
            Effect.ensuring(closeEventSubscription),
            Effect.forkDetach,
          );
        // A failed start can interrupt the fork before it begins executing
        // its finalizer. Close explicitly after joining it as well.
        const interruptProviderEvents = Fiber.interrupt(providerEventFiber).pipe(
          Effect.andThen(closeEventSubscription),
        );

        // A provider turn is a sign that the session is still alive. Keep
        // its already-issued MCP credential valid even when the agent goes
        // a long time between browser-tool calls.
        const touchMcpCredential = McpSessionRegistry.touchActiveMcpThread(input.run.threadId).pipe(
          Effect.ignoreCause({
            log: true,
            message: "Failed to refresh MCP credential liveness.",
          }),
        );
        yield* touchMcpCredential;
        const appContext = yield* McpAppModelContext.forProvider(
          mcpAppModelContext,
          input.run.threadId,
        );
        const compact =
          input.message.attachments.length === 0 &&
          input.message.text.trim().toLowerCase() === "/compact";
        const inbox =
          input.reattach === true ||
          input.resume === true ||
          compact ||
          (parseGoalCommand(input.message) !== null && hasNativeGoals(input.session))
            ? { texts: [], reports: [], throughId: null }
            : yield* remoteReportInbox
                .pending(input.run.threadId)
                .pipe(
                  Effect.catch((cause) =>
                    Effect.logWarning("Failed to read remote report inbox.", { cause }).pipe(
                      Effect.as({ texts: [], reports: [], throughId: null }),
                    ),
                  ),
                );
        const consumeReports =
          inbox.throughId === null
            ? Effect.void
            : remoteReportInbox
                .consume(input.run.threadId, inbox.throughId)
                .pipe(
                  Effect.catch((cause) =>
                    Effect.logWarning("Failed to consume remote report inbox.", { cause }),
                  ),
                );
        const inputDelivery = yield* makeRunInputDelivery(
          eventSink,
          idAllocator,
          input,
          consumeReports,
        );
        const turnInput = {
          ...(inputDelivery === undefined ? {} : { inputDelivery }),
          ...ProviderAdapter.turnMemoryHooks(input),
          ...(input.cloudSource === undefined ? {} : { cloudSource: input.cloudSource }),
          ...(input.cloudLaunchSource === undefined
            ? {}
            : { cloudLaunchSource: input.cloudLaunchSource }),
          ...(cloud
            ? {
                commitCloudTaskMetadata: (
                  nativeId: string,
                  metadata: ProviderAdapter.ProviderAdapterV2CloudTaskMetadata,
                ) =>
                  Deferred.await(cloudRunSubscriptionClosed).pipe(
                    Effect.andThen(
                      Effect.gen(function* () {
                        yield* eventSink.writeCloudTaskMetadata({
                          eventId: yield* idAllocator.allocate.event({
                            threadId: input.run.threadId,
                          }),
                          threadId: input.run.threadId,
                          providerThreadId: input.providerThread.id,
                          providerSessionId: input.providerSessionId,
                          providerInstanceId: input.run.providerInstanceId,
                          runId: input.run.id,
                          activeAttemptId: input.attempt.id,
                          expectedLastRunOrdinal: input.run.ordinal,
                          nativeId,
                          metadata,
                        });
                      }),
                    ),
                    Effect.tapError(() =>
                      Effect.logWarning("Cloud metadata persistence failed", {
                        runId: input.run.id,
                      }),
                    ),
                    Effect.mapError(
                      (cause) =>
                        new ProviderAdapter.ProviderAdapterProtocolError({
                          driver: input.session.driver,
                          detail: "Cloud metadata persistence failed",
                          cause,
                        }),
                    ),
                  ),
                commitCloudTask: (
                  task: import("@goat/contracts").OrchestrationV2CloudTask,
                  refs?: Pick<
                    OrchestrationV2ProviderThread,
                    "nativeThreadRef" | "nativeConversationHeadRef"
                  >,
                ) =>
                  Effect.gen(function* () {
                    const now = yield* DateTime.now;
                    const latest = yield* Ref.get(latestProviderThread);
                    const updated = { ...latest, ...refs, cloudTask: task, updatedAt: now };
                    const result = yield* eventSink.writeIfRunCurrent({
                      threadId: input.run.threadId,
                      runId: input.run.id,
                      activeAttemptId: input.attemptId,
                      expectedStatus: "running",
                      events: [
                        {
                          id: yield* idAllocator.allocate.event({ threadId: input.run.threadId }),
                          type: "provider-thread.updated",
                          threadId: input.run.threadId,
                          providerInstanceId: input.run.providerInstanceId,
                          occurredAt: now,
                          payload: updated,
                        },
                      ],
                    });
                    if (!result.committed)
                      return yield* new ProviderAdapter.ProviderAdapterTurnStartError({
                        driver: input.session.driver,
                        threadId: input.run.threadId,
                        providerThreadId: latest.id,
                        runId: input.run.id,
                        cause: "Cloud task ownership changed before acceptance was persisted.",
                      });
                    yield* Ref.set(latestProviderThread, updated);
                  }).pipe(
                    Effect.mapError(
                      (cause) =>
                        new ProviderAdapter.ProviderAdapterTurnStartError({
                          driver: input.session.driver,
                          threadId: input.run.threadId,
                          providerThreadId: input.providerThread.id,
                          runId: input.run.id,
                          cause,
                        }),
                    ),
                  ),
              }
            : {}),
          appThread: input.appThread,
          threadId: input.run.threadId,
          runId: input.run.id,
          runOrdinal: input.run.ordinal,
          providerTurnOrdinal: input.providerTurnOrdinal,
          ...(input.nativeThreadHasTurns === undefined
            ? {}
            : { nativeThreadHasTurns: input.nativeThreadHasTurns }),
          ...(input.run.restartContinuationOfRunId === undefined
            ? {}
            : {
                restartContinuationOfRunId: input.run.restartContinuationOfRunId,
              }),
          attemptId: input.attemptId,
          rootNodeId: input.rootNode.id,
          providerThread: input.providerThread,
          message:
            compact || inbox.texts.length === 0
              ? input.message
              : {
                  ...input.message,
                  text: turnText(input.message, inbox.reports),
                },
          modelSelection: input.modelSelection,
          runtimePolicy: input.runtimePolicy,
          ...(appContext.length === 0 ? {} : { appContext }),
        };
        // Check after the context read: ingestion can settle the run while
        // it awaits. A failed ownership read fails the start below.
        const shouldStart =
          input.shouldStartProviderTurn === undefined
            ? Exit.succeed(true)
            : yield* Effect.exit(input.shouldStartProviderTurn());
        if (Exit.isSuccess(shouldStart) && !shouldStart.value) {
          yield* interruptProviderEvents;
          return;
        }
        const refusal =
          Exit.isSuccess(shouldStart) && input.providerInputRefusal !== undefined
            ? yield* input.providerInputRefusal
            : undefined;
        if (refusal !== undefined) {
          yield* interruptProviderEvents;
          yield* writeFinalRunEvents({
            run: input.run,
            rootNode: input.rootNode,
            checkpointScope: input.checkpointScope,
            providerThread: input.providerThread,
            attempt: input.attempt,
            writeIfRunCurrent: { activeAttemptId: input.attempt.id, expectedStatus: "running" },
            terminal: makeFailedTerminalEvent(refusal, (yield* Ref.get(latestTurnItemOrdinal)) + 1),
            failureItemPersisted: false,
            refreshAfterTurn,
          }).pipe(
            Effect.mapError(
              (cause) =>
                new RunExecutionStartError({
                  commandId: input.commandId,
                  runId: input.run.id,
                  cause,
                }),
            ),
          );
          return;
        }

        const startTurn = providerTurnOperation(
          input,
          turnInput,
          compact,
          input.reattach === true ? { cloudTask: input.providerThread.cloudTask! } : null,
        );
        yield* Effect.andThen(
          shouldStart,
          submitProviderInput(input.session, inputDelivery, startTurn),
        ).pipe(
          // Wait for acceptance so abandoned startup cannot leave a refresher
          // on the already-detached ingestion fiber.
          Effect.tap(() =>
            Fiber.await(providerEventFiber).pipe(
              Effect.raceFirst(touchMcpCredential.pipe(Effect.delay("1 hour"), Effect.forever)),
              Effect.forkDetach,
            ),
          ),
          Effect.catchCause((cause) => {
            // The start service owns attachment failure settlement and its retry budget.
            if (input.reattach === true)
              return interruptProviderEvents.pipe(
                Effect.andThen(
                  Effect.fail(
                    new RunExecutionStartError({
                      commandId: input.commandId,
                      runId: input.run.id,
                      cause,
                    }),
                  ),
                ),
              );
            return Effect.logError("orchestration V2 provider turn start failed", {
              runId: input.run.id,
              cause,
            }).pipe(
              Effect.andThen(interruptProviderEvents),
              // A provider can report the turn live before its start call
              // fails. Left running, it keeps the native thread busy and the
              // next run on it never gets a turn of its own (#489). Ingestion
              // is already cut, so this stop cannot settle the run as
              // interrupted ahead of the failure below.
              Effect.andThen(Ref.get(liveRootProviderTurn)),
              Effect.flatMap((liveProviderTurn) =>
                liveProviderTurn === null
                  ? Effect.void
                  : Ref.get(latestProviderThread).pipe(
                      Effect.flatMap((providerThread) =>
                        input.session.interruptTurn({
                          providerThread,
                          providerTurnId: liveProviderTurn.id,
                        }),
                      ),
                      Effect.catchCauseIf(
                        (interruptCause) => !Cause.hasInterruptsOnly(interruptCause),
                        (interruptCause) =>
                          Effect.logWarning(
                            "orchestration V2 could not stop a provider turn whose start failed",
                            {
                              runId: input.run.id,
                              providerTurnId: liveProviderTurn.id,
                              cause: interruptCause,
                            },
                          ),
                      ),
                    ),
              ),
              Effect.andThen(Ref.get(latestProviderThread)),
              Effect.flatMap((providerThread) =>
                Ref.get(latestTurnItemOrdinal).pipe(
                  Effect.flatMap((latestItemOrdinal) =>
                    Ref.get(openRunOwnedSubagents).pipe(
                      Effect.flatMap((openSubagents) =>
                        Ref.get(liveRootProviderTurn).pipe(
                          Effect.flatMap((liveProviderTurn) =>
                            withAgentOom(
                              input.run.threadId,
                              makeProviderFailure({
                                cause: Cause.squash(cause),
                                class: Exit.isFailure(shouldStart) ? "unknown" : "provider_error",
                              }),
                            ).pipe(
                              Effect.provideService(AgentScope, agentScope),
                              Effect.flatMap((failure) =>
                                writeFinalRunEvents({
                                  run: input.run,
                                  rootNode: input.rootNode,
                                  checkpointScope: input.checkpointScope,
                                  providerThread,
                                  ...(liveProviderTurn === null ? {} : { liveProviderTurn }),
                                  attempt: input.attempt,
                                  writeIfRunCurrent: {
                                    activeAttemptId: input.attempt.id,
                                    expectedStatus: "running",
                                  },
                                  openRunOwnedSubagents: openSubagents,
                                  terminationCause: providerProcessExitCause(Cause.squash(cause))
                                    ? "provider_process_exit"
                                    : "provider_error",
                                  terminal: makeFailedTerminalEvent(failure, latestItemOrdinal + 1),
                                  failureItemPersisted: false,
                                  refreshAfterTurn,
                                }),
                              ),
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              ),
              Effect.mapError(
                (writeCause) =>
                  new RunExecutionStartError({
                    commandId: input.commandId,
                    runId: input.run.id,
                    cause: { start: cause, write: writeCause },
                  }),
              ),
            );
          }),
        );
      }),
    } satisfies RunExecutionServiceV2Shape);
  }),
);

/**
 * Clients send Stop without a reason; server callers acting for an agent
 * always set one, so a missing reason means a person stopped the run.
 */
export const USER_STOP_REASON = "Stopped by user";
