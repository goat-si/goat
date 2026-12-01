import type {
  OrchestrationV2ContextHandoff,
  OrchestrationV2DomainEvent,
  OrchestrationV2ExecutionNode,
  OrchestrationV2Message,
  OrchestrationV2ProviderThread,
  OrchestrationV2Run,
  OrchestrationV2RunAttempt,
  OrchestrationV2ThreadProjection,
  OrchestrationV2TurnItem,
  ProviderDriverKind,
} from "@goat/contracts";
import type { IdAllocatorV2 } from "@goat/provider-core/server/IdAllocator";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import type { EventSinkV2 } from "./EventSink.ts";
import { settledBeforeStartRun } from "./runTerminationCause.ts";

export function makeSettleRunBeforeStart({
  eventSink,
  idAllocator,
  projection,
  run,
  rootNode,
  attempt,
  expectedStartStatus,
}: {
  readonly eventSink: EventSinkV2["Service"];
  readonly idAllocator: IdAllocatorV2["Service"];
  readonly projection: Pick<OrchestrationV2ThreadProjection, "thread" | "turnItems">;
  readonly run: OrchestrationV2Run;
  readonly rootNode: OrchestrationV2ExecutionNode;
  readonly attempt: OrchestrationV2RunAttempt;
  readonly expectedStartStatus: "starting" | "running";
}) {
  const runId = run.id;
  return Effect.fn("orchestrationV2.providerTurnStart.settleBeforeStart")(function* (input: {
    readonly signal: string;
    readonly status: "completed" | "failed";
    readonly now: DateTime.Utc;
    readonly startedAt?: DateTime.Utc;
    readonly providerInstanceId: OrchestrationV2Run["providerInstanceId"];
    readonly itemProviderThreadId: OrchestrationV2ProviderThread["id"] | null;
    readonly item:
      | Pick<Extract<OrchestrationV2TurnItem, { type: "error" }>, "type" | "title" | "failure">
      | Pick<
          Extract<OrchestrationV2TurnItem, { type: "compaction" }>,
          "type" | "title" | "driver" | "summary"
        >
      | Pick<
          Extract<OrchestrationV2TurnItem, { type: "command_execution" }>,
          "type" | "title" | "input" | "output" | "exitCode"
        >;
    readonly providerThreadUpdate?: OrchestrationV2ProviderThread;
  }) {
    const { now, status } = input;
    const started = input.startedAt === undefined ? {} : { startedAt: input.startedAt };
    const item: OrchestrationV2TurnItem = {
      id: idAllocator.derive.runSignalTurnItem({ runId, signal: input.signal }),
      threadId: projection.thread.id,
      runId,
      nodeId: rootNode.id,
      providerThreadId: input.itemProviderThreadId,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal:
        Math.max(
          0,
          ...projection.turnItems
            .filter((item) => item.runId === runId)
            .map((item) => item.ordinal),
        ) + 1,
      status,
      startedAt: now,
      completedAt: now,
      updatedAt: now,
      ...input.item,
    };
    const eventPayloads = [
      { type: "turn-item.updated", payload: item },
      { type: "run.updated", payload: settledBeforeStartRun(run, input, started) },
      {
        type: "run-attempt.updated",
        payload: { ...attempt, status, ...started, completedAt: now },
      },
      {
        type: "node.updated",
        payload: { ...rootNode, status, ...started, completedAt: now },
      },
      ...(input.providerThreadUpdate === undefined
        ? []
        : [
            {
              type: "provider-thread.updated" as const,
              payload: input.providerThreadUpdate,
            },
          ]),
    ] as const;
    const events = yield* Effect.forEach(eventPayloads, (event) =>
      Effect.gen(function* () {
        return {
          ...event,
          id: yield* idAllocator.allocate.event({ threadId: projection.thread.id }),
          threadId: projection.thread.id,
          runId,
          nodeId: rootNode.id,
          providerInstanceId: input.providerInstanceId,
          occurredAt: now,
        } satisfies OrchestrationV2DomainEvent;
      }),
    );
    yield* eventSink.writeIfRunCurrent({
      threadId: projection.thread.id,
      runId,
      activeAttemptId: attempt.id,
      expectedStatus: expectedStartStatus,
      events,
    });
  });
}

// A compaction carries no inline history, so with a full summary still pending the native
// session holds none of the conversation: compacting it would summarize nothing.
export const rejectPendingSummaryCompaction = Effect.fn(
  "orchestrationV2.providerTurnStart.rejectPendingSummaryCompaction",
)(function* (input: {
  readonly session: { readonly injectHistory?: unknown; readonly driver: ProviderDriverKind };
  readonly providerMessage: Pick<OrchestrationV2Message, "attachments" | "text">;
  readonly handoffs: ReadonlyArray<OrchestrationV2ContextHandoff>;
  readonly providerThread: OrchestrationV2ProviderThread;
  readonly run: Pick<OrchestrationV2Run, "providerInstanceId">;
  readonly settleRunBeforeStart: ReturnType<typeof makeSettleRunBeforeStart>;
}) {
  const { session, providerMessage, handoffs, providerThread, run, settleRunBeforeStart } = input;
  if (
    session.injectHistory !== undefined ||
    providerMessage.attachments.length > 0 ||
    providerMessage.text.trim().toLowerCase() !== "/compact" ||
    !handoffs.some(
      (handoff) =>
        handoff.strategy === "full_thread_summary" &&
        (providerThread.nativeThreadRef === null ||
          handoff.delivery?.nativeThreadId !== providerThread.nativeThreadRef.nativeId ||
          handoff.delivery.status === "pending"),
    )
  ) {
    return false;
  }
  const now = yield* DateTime.now;
  yield* settleRunBeforeStart({
    signal: "empty-compaction",
    status: "failed",
    now,
    startedAt: now,
    providerInstanceId: run.providerInstanceId,
    itemProviderThreadId: providerThread.id,
    item: {
      type: "compaction",
      title: "Nothing to compact yet",
      driver: session.driver,
      summary:
        "This thread's earlier conversation reaches the agent with your next message. Send a message before compacting.",
    },
    providerThreadUpdate: {
      ...providerThread,
      status:
        providerThread.status === "error"
          ? "error"
          : providerThread.nativeThreadRef === null
            ? "not_loaded"
            : "idle",
      updatedAt: now,
    },
  });
  return true;
});
