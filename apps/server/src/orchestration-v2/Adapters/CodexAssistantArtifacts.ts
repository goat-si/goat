import {
  ProviderDriverKind,
  type AssistantMessagePhase,
  type OrchestrationV2ConversationMessage,
  type OrchestrationV2ExecutionNode,
  type OrchestrationV2PlanArtifact,
  type OrchestrationV2TurnItem,
  type OrchestrationV2ProviderThread,
  type PlanId,
  type ProviderTurnId,
  type NodeId,
  type RunId,
  type ThreadId,
} from "@goat/contracts";
import type * as IdAllocator from "@goat/provider-core/server/IdAllocator";
import type * as DateTime from "effect/DateTime";
const CODEX_PROVIDER = ProviderDriverKind.make("codex");
export function buildCodexAssistantArtifacts(
  idAllocator: IdAllocator.IdAllocatorV2["Service"],
  context: {
    projectionThreadId: ThreadId;
    projectionRunId: RunId | null;
    itemParentNodeId: NodeId;
    rootNodeId: NodeId;
    providerThread: OrchestrationV2ProviderThread;
    providerTurnId: ProviderTurnId;
    messagePhases: ReadonlyMap<string, AssistantMessagePhase>;
    asyncMessageIds: ReadonlySet<string>;
  },
  item: { id: string; text: string; interrupted?: boolean },
  completed: boolean,
  ordinal: number,
  startedAt: DateTime.Utc,
  updatedAt: DateTime.Utc,
) {
  const completedAt = completed ? updatedAt : null;
  const status = item.interrupted ? "interrupted" : completed ? "completed" : "running";
  const nodeId = idAllocator.derive.nodeFromProviderItem({
    driver: CODEX_PROVIDER,
    nativeItemId: item.id,
  });
  const messageId = idAllocator.derive.messageFromProviderItem({
    driver: CODEX_PROVIDER,
    nativeItemId: item.id,
  });
  const turnItemId = idAllocator.derive.turnItemFromProviderItem({
    driver: CODEX_PROVIDER,
    nativeItemId: item.id,
  });
  const node: OrchestrationV2ExecutionNode = {
    id: nodeId,
    threadId: context.projectionThreadId,
    runId: context.projectionRunId,
    parentNodeId: context.itemParentNodeId,
    rootNodeId: context.rootNodeId,
    kind: "assistant_message",
    status,
    countsForRun: false,
    providerThreadId: context.providerThread.id,
    providerTurnId: context.providerTurnId,
    nativeItemRef: { driver: CODEX_PROVIDER, nativeId: item.id, strength: "strong" },
    runtimeRequestId: null,
    checkpointScopeId: null,
    startedAt,
    completedAt,
  };
  const message: OrchestrationV2ConversationMessage = {
    createdBy: "agent",
    creationSource: "provider",
    id: messageId,
    threadId: context.projectionThreadId,
    runId: context.projectionRunId,
    nodeId,
    role: "assistant",
    text: item.text,
    attachments: [],
    streaming: !completed,
    createdAt: startedAt,
    updatedAt,
  };
  const turnItem = {
    id: turnItemId,
    threadId: context.projectionThreadId,
    runId: context.projectionRunId,
    nodeId,
    providerThreadId: context.providerThread.id,
    providerTurnId: context.providerTurnId,
    nativeItemRef: { driver: CODEX_PROVIDER, nativeId: item.id, strength: "strong" },
    parentItemId: null,
    ordinal,
    status,
    title: null,
    startedAt,
    completedAt,
    updatedAt,
    type: "assistant_message",
    ...(context.messagePhases.has(item.id) ? { phase: context.messagePhases.get(item.id) } : {}),
    ...(context.asyncMessageIds.has(item.id) ? { delivery: "async" as const } : {}),
    messageId,
    text: item.text,
    streaming: !completed,
  } satisfies OrchestrationV2TurnItem;
  return { node, message, turnItem };
}

export function buildCodexProposedPlanArtifacts(
  idAllocator: IdAllocator.IdAllocatorV2["Service"],
  input: {
    readonly context: {
      readonly projectionThreadId: ThreadId;
      readonly projectionRunId: RunId | null;
      readonly itemParentNodeId: NodeId;
      readonly rootNodeId: NodeId;
      readonly providerThread: OrchestrationV2ProviderThread;
      readonly providerTurnId: ProviderTurnId;
    };
    readonly nativeItemId: string;
    readonly planId: PlanId;
    readonly ordinal: number;
    readonly startedAt: DateTime.Utc;
    readonly updatedAt: DateTime.Utc;
    readonly status: OrchestrationV2PlanArtifact["status"];
    readonly markdown: string;
    readonly completed?: boolean;
    readonly interrupted?: boolean;
  },
) {
  const ended = input.completed === true || input.interrupted === true;
  const lifecycle = input.interrupted === true ? "interrupted" : ended ? "completed" : "running";
  const completedAt = ended ? input.updatedAt : null;
  const nodeId = idAllocator.derive.nodeFromProviderItem({
    driver: CODEX_PROVIDER,
    nativeItemId: input.nativeItemId,
  });
  const turnItemId = idAllocator.derive.turnItemFromProviderItem({
    driver: CODEX_PROVIDER,
    nativeItemId: input.nativeItemId,
  });
  const nativeItemRef = {
    driver: CODEX_PROVIDER,
    nativeId: input.nativeItemId,
    strength: "strong" as const,
  };
  const plan: OrchestrationV2PlanArtifact = {
    id: input.planId,
    threadId: input.context.projectionThreadId,
    runId: input.context.projectionRunId,
    nodeId,
    kind: "proposed_plan",
    status: input.status,
    markdown: input.markdown,
  };
  const node: OrchestrationV2ExecutionNode = {
    id: nodeId,
    threadId: input.context.projectionThreadId,
    runId: input.context.projectionRunId,
    parentNodeId: input.context.itemParentNodeId,
    rootNodeId: input.context.rootNodeId,
    kind: "plan",
    status: lifecycle,
    countsForRun: false,
    providerThreadId: input.context.providerThread.id,
    providerTurnId: input.context.providerTurnId,
    nativeItemRef,
    runtimeRequestId: null,
    checkpointScopeId: null,
    startedAt: input.startedAt,
    completedAt,
  };
  const turnItem: OrchestrationV2TurnItem = {
    id: turnItemId,
    threadId: input.context.projectionThreadId,
    runId: input.context.projectionRunId,
    nodeId,
    providerThreadId: input.context.providerThread.id,
    providerTurnId: input.context.providerTurnId,
    nativeItemRef,
    parentItemId: null,
    ordinal: input.ordinal,
    status: lifecycle,
    title: null,
    startedAt: input.startedAt,
    completedAt,
    updatedAt: input.updatedAt,
    type: "proposed_plan",
    planId: input.planId,
    markdown: input.markdown,
    streaming: !ended,
  };
  return { node, plan, turnItem };
}
