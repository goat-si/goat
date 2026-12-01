import {
  isProviderNativeSubagentThread,
  type EventId,
  type OrchestrationV2DomainEvent,
  type OrchestrationV2Run,
  type OrchestrationV2ThreadProjection,
  type TurnItemId,
} from "@goat/contracts";
import type * as DateTime from "effect/DateTime";

export const cancelledItem = (
  item: OrchestrationV2ThreadProjection["turnItems"][number],
  now: DateTime.Utc,
): OrchestrationV2ThreadProjection["turnItems"][number] =>
  item.type === "secret_request" && item.secretStatus === "pending"
    ? {
        ...item,
        status: "cancelled",
        secretStatus: "cancelled",
        completedAt: now,
        updatedAt: now,
        ...(item.handoff
          ? {
              handoff: {
                ...item.handoff,
                state: "cancelled" as const,
                resolvedAt: now,
                actor: { type: "server" as const },
              },
            }
          : {}),
      }
    : {
        ...item,
        ...("streaming" in item ? { streaming: false } : {}),
        status: "cancelled",
        completedAt: now,
        updatedAt: now,
      };

export function isBackgroundCapableTurnItemType(type: string): boolean {
  return type === "command_execution" || type === "dynamic_tool" || type === "subagent";
}

export function recoveryNotice(input: {
  readonly eventId: EventId;
  readonly itemId: TurnItemId;
  readonly run: OrchestrationV2Run;
  readonly now: DateTime.Utc;
  readonly trigger: "startup" | "shutdown";
  readonly detail: string;
}): OrchestrationV2DomainEvent {
  const { eventId, itemId, run, now, trigger, detail } = input;
  return {
    id: eventId,
    type: "turn-item.updated",
    threadId: run.threadId,
    runId: run.id,
    ...(run.rootNodeId === null ? {} : { nodeId: run.rootNodeId }),
    providerInstanceId: run.providerInstanceId,
    occurredAt: now,
    payload: {
      id: itemId,
      threadId: run.threadId,
      runId: run.id,
      nodeId: run.rootNodeId,
      providerThreadId: run.providerThreadId,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 0,
      status: "completed",
      title: trigger === "startup" ? "Server restarted" : "Server shut down",
      startedAt: now,
      completedAt: now,
      updatedAt: now,
      type: "system_notice",
      message: detail,
    },
  };
}

export function classifyPendingRuntimeRequests(
  projection: Pick<OrchestrationV2ThreadProjection, "thread" | "runtimeRequests" | "turnItems">,
) {
  const pendingRequests = projection.runtimeRequests.filter(
    (request) => request.status === "pending",
  );
  const questionItems = new Map(
    (projection.turnItems ?? []).flatMap((item) =>
      item.type === "user_input_request" ? [[item.requestId, item] as const] : [],
    ),
  );
  // A lost callback can be replaced by a new user message for persisted questions.
  const questions = pendingRequests.filter((request) => {
    const item = questionItems.get(request.id);
    return (
      request.kind === "user_input" &&
      request.responseCapability.type === "live" &&
      item?.nodeId === request.nodeId &&
      item.questions.length > 0 &&
      item.questions.every((question) => question.question.trim().length > 0) &&
      !isProviderNativeSubagentThread(projection.thread)
    );
  });
  const recoveredRequestIds = new Set(questions.map((request) => request.id));
  // An orphaned message-mode question has no card to answer or dismiss.
  const messageRequests = pendingRequests.filter(
    (request) =>
      recoveredRequestIds.has(request.id) ||
      (request.responseCapability.type === "message" &&
        (request.kind !== "user_input" ||
          questionItems.get(request.id)?.nodeId === request.nodeId)),
  );
  const messageRequestIds = new Set(messageRequests.map((request) => request.id));
  const messageRequestNodeIds = new Set(messageRequests.map((request) => request.nodeId));
  const requests = pendingRequests.filter((request) => !messageRequestIds.has(request.id));
  return { questions, messageRequestNodeIds, requests };
}
