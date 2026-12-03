import type { OrchestrationV2ThreadProjection, OrchestrationV2TurnItem } from "@goat/contracts";

const ACTIVE_RUN_STATUSES = new Set(["queued", "preparing", "starting", "running", "waiting"]);
const MERGE_BACK_RUN_STATUSES = new Set(["waiting", "completed"]);
const ACTIVE_WORK_STATUSES = new Set(["pending", "starting", "running", "waiting"]);
const ACTIVE_PROVIDER_TURN_STATUSES = new Set(["starting", "running", "waiting"]);
const ACTIVE_REQUEST_STATUSES = new Set(["pending", "waiting"]);
const ACTIVE_CHECKPOINT_STATUSES = new Set(["pending", "capturing"]);
const ACTIVE_TRANSFER_STATUSES = new Set(["pending", "running", "waiting"]);

export interface BoundedCohortAnchors {
  readonly latestRunId: string | undefined;
  readonly latestMergeBackRunId: string | undefined;
  readonly latestTodoList: OrchestrationV2ThreadProjection["plans"][number] | undefined;
  readonly latestStartedProviderRunId: string | undefined;
  readonly latestReadyCheckpointId: string | undefined;
  readonly latestReadyHandoffId: string | undefined;
}

export function messagesForBoundedProjection(
  projection: OrchestrationV2ThreadProjection,
  turnItems: ReadonlyArray<OrchestrationV2TurnItem>,
  retainedRuns: ReadonlyArray<OrchestrationV2ThreadProjection["runs"][number]>,
  latestRunId: string | undefined,
): OrchestrationV2ThreadProjection["messages"] {
  const retainedMessageIds = new Set<string>();
  for (const item of turnItems) {
    if ("messageId" in item) retainedMessageIds.add(String(item.messageId));
  }
  const activeOrLatestRunIds = new Set<string>();
  for (const run of retainedRuns) {
    const runId = String(run.id);
    if (runId === latestRunId || ACTIVE_RUN_STATUSES.has(run.status)) {
      activeOrLatestRunIds.add(runId);
      if (run.userMessageId !== undefined) retainedMessageIds.add(String(run.userMessageId));
    }
  }
  return projection.messages.filter(
    (message) =>
      retainedMessageIds.has(String(message.id)) ||
      (message.runId !== null && activeOrLatestRunIds.has(String(message.runId))) ||
      // Keep the workflow script outside the history window; clients use it to open the coordinator thread.
      message.workflowScript === true,
  );
}

export function computeBoundedCohortAnchors(
  projection: OrchestrationV2ThreadProjection,
): BoundedCohortAnchors {
  const runs = projection.runs ?? [];
  const runOrdinals = new Map<string, number>();
  let latestRun: (typeof runs)[number] | undefined;
  let latestMergeBackRun: (typeof runs)[number] | undefined;
  let latestStartedProviderRun: (typeof runs)[number] | undefined;
  for (const run of runs) {
    runOrdinals.set(String(run.id), run.ordinal);
    if (latestRun === undefined || run.ordinal > latestRun.ordinal) latestRun = run;
    if (
      MERGE_BACK_RUN_STATUSES.has(run.status) &&
      (latestMergeBackRun === undefined || run.ordinal > latestMergeBackRun.ordinal)
    ) {
      latestMergeBackRun = run;
    }
    if (
      run.providerThreadId != null &&
      run.startedAt != null &&
      (latestStartedProviderRun === undefined || run.ordinal > latestStartedProviderRun.ordinal)
    ) {
      latestStartedProviderRun = run;
    }
  }

  let latestTodoList: (typeof projection.plans)[number] | undefined;
  let latestTodoListOrdinal = -1;
  for (const plan of projection.plans ?? []) {
    const ordinal = plan.runId === null ? undefined : runOrdinals.get(String(plan.runId));
    if (
      plan.kind === "todo_list" &&
      plan.status !== "superseded" &&
      ordinal !== undefined &&
      ordinal >= latestTodoListOrdinal
    ) {
      latestTodoList = plan;
      latestTodoListOrdinal = ordinal;
    }
  }

  let latestReadyCheckpoint: (typeof projection.checkpoints)[number] | undefined;
  for (const cp of projection.checkpoints ?? []) {
    if (
      cp.status === "ready" &&
      cp.appRunOrdinal != null &&
      (latestReadyCheckpoint === undefined ||
        cp.appRunOrdinal > (latestReadyCheckpoint.appRunOrdinal ?? -1))
    ) {
      latestReadyCheckpoint = cp;
    }
  }

  let latestReadyHandoffId: string | undefined;
  const handoffs = projection.contextHandoffs ?? [];
  for (let index = handoffs.length - 1; index >= 0; index -= 1) {
    const handoff = handoffs[index];
    if (handoff?.status === "ready") {
      latestReadyHandoffId = String(handoff.id);
      break;
    }
  }

  return {
    latestRunId: latestRun ? String(latestRun.id) : undefined,
    latestMergeBackRunId: latestMergeBackRun ? String(latestMergeBackRun.id) : undefined,
    latestTodoList,
    latestStartedProviderRunId: latestStartedProviderRun
      ? String(latestStartedProviderRun.id)
      : undefined,
    latestReadyCheckpointId: latestReadyCheckpoint ? String(latestReadyCheckpoint.id) : undefined,
    latestReadyHandoffId,
  };
}

function closeParentIds<T>(
  ids: Set<string>,
  byId: ReadonlyMap<string, T>,
  parentOf: (record: T) => string | null | undefined,
): void {
  for (const id of ids) {
    const record = byId.get(id);
    const parent = record === undefined ? null : parentOf(record);
    if (parent != null) ids.add(String(parent));
  }
}

export function pruneProjectionCohorts(
  projection: OrchestrationV2ThreadProjection,
  retainedItems: ReadonlyArray<OrchestrationV2TurnItem>,
  anchors: BoundedCohortAnchors,
  stripCohortDetails: boolean,
): OrchestrationV2ThreadProjection {
  const visibleRunIds = new Set<string>();
  const visibleNodeIds = new Set<string>();
  const visibleProviderTurnIds = new Set<string>();
  const visibleRequestIds = new Set<string>();
  const visiblePlanIds = new Set<string>();
  const visibleCheckpointIds = new Set<string>();
  const visibleScopeIds = new Set<string>();
  const visibleHandoffIds = new Set<string>();

  for (const item of retainedItems) {
    if (item.runId != null) visibleRunIds.add(String(item.runId));
    if (item.nodeId != null) visibleNodeIds.add(String(item.nodeId));
    if (item.providerTurnId != null) visibleProviderTurnIds.add(String(item.providerTurnId));
    if (item.type === "subagent") visibleNodeIds.add(String(item.subagentId));
    if (item.type === "user_input_request" || item.type === "approval_request")
      visibleRequestIds.add(String(item.requestId));
    if (item.type === "proposed_plan" || item.type === "todo_list")
      visiblePlanIds.add(String(item.planId));
    if (item.type === "checkpoint") {
      visibleCheckpointIds.add(String(item.checkpointId));
      visibleScopeIds.add(String(item.scopeId));
    }
    if (item.type === "handoff") visibleHandoffIds.add(String(item.contextHandoffId));
  }

  const runs = (projection.runs ?? []).filter(
    (run) =>
      run.status === undefined ||
      ACTIVE_RUN_STATUSES.has(run.status) ||
      String(run.id) === anchors.latestRunId ||
      String(run.id) === anchors.latestMergeBackRunId ||
      (anchors.latestTodoList?.runId != null &&
        String(run.id) === String(anchors.latestTodoList.runId)) ||
      (anchors.latestTodoList !== undefined &&
        String(run.id) === anchors.latestStartedProviderRunId) ||
      visibleRunIds.has(String(run.id)),
  );
  const retainedRunIds = new Set(runs.map((run) => String(run.id)));

  const attempts = (projection.attempts ?? []).filter(
    (attempt) =>
      (attempt.status === undefined && attempt.runId === undefined) ||
      ACTIVE_WORK_STATUSES.has(attempt.status) ||
      (attempt.runId != null && retainedRunIds.has(String(attempt.runId))),
  );

  const retainedNodeIds = new Set<string>(visibleNodeIds);
  for (const run of runs) if (run.rootNodeId != null) retainedNodeIds.add(String(run.rootNodeId));
  for (const attempt of attempts)
    if (attempt.rootNodeId != null) retainedNodeIds.add(String(attempt.rootNodeId));
  for (const request of projection.runtimeRequests ?? [])
    if (ACTIVE_REQUEST_STATUSES.has(request.status) && request.nodeId != null)
      retainedNodeIds.add(String(request.nodeId));
  for (const subagent of projection.subagents ?? [])
    if (ACTIVE_WORK_STATUSES.has(subagent.status) && subagent.parentNodeId != null)
      retainedNodeIds.add(String(subagent.parentNodeId));
  for (const turn of projection.providerTurns ?? [])
    if (ACTIVE_PROVIDER_TURN_STATUSES.has(turn.status) && turn.nodeId != null)
      retainedNodeIds.add(String(turn.nodeId));

  const nodeById = new Map<string, (typeof projection.nodes)[number]>();
  for (const node of projection.nodes ?? []) {
    nodeById.set(String(node.id), node);
    if (ACTIVE_WORK_STATUSES.has(node.status)) retainedNodeIds.add(String(node.id));
  }
  closeParentIds(retainedNodeIds, nodeById, (node) => node.parentNodeId);
  const nodes = (projection.nodes ?? []).filter(
    (node) => node.status === undefined || retainedNodeIds.has(String(node.id)),
  );

  const subagents = (projection.subagents ?? []).filter(
    (subagent) =>
      subagent.status === undefined ||
      ACTIVE_WORK_STATUSES.has(subagent.status) ||
      visibleNodeIds.has(String(subagent.id)) ||
      (subagent.runId != null && retainedRunIds.has(String(subagent.runId))) ||
      (subagent.parentNodeId != null && retainedNodeIds.has(String(subagent.parentNodeId))),
  );

  const providerTurns = (projection.providerTurns ?? []).filter(
    (turn) =>
      turn.status === undefined ||
      ACTIVE_PROVIDER_TURN_STATUSES.has(turn.status) ||
      visibleProviderTurnIds.has(String(turn.id)) ||
      (turn.nodeId != null && retainedNodeIds.has(String(turn.nodeId))),
  );

  const runtimeRequests = (projection.runtimeRequests ?? []).filter(
    (request) =>
      request.status === undefined ||
      ACTIVE_REQUEST_STATUSES.has(request.status) ||
      visibleRequestIds.has(String(request.id)) ||
      (request.nodeId != null && retainedNodeIds.has(String(request.nodeId))) ||
      (request.providerTurnId != null &&
        visibleProviderTurnIds.has(String(request.providerTurnId))),
  );

  const plans = (projection.plans ?? [])
    .filter(
      (plan) =>
        plan.status === "active" ||
        plan.id === anchors.latestTodoList?.id ||
        visiblePlanIds.has(String(plan.id)),
    )
    .map((plan) =>
      !stripCohortDetails || plan.status === "active" || plan.id === anchors.latestTodoList?.id
        ? plan
        : plan.kind === "proposed_plan"
          ? { ...plan, markdown: "", detailInTurnItem: true as const }
          : { ...plan, explanation: undefined, detailInTurnItem: true as const },
    );

  const checkpoints = (projection.checkpoints ?? []).filter(
    (cp) =>
      cp.status === undefined ||
      ACTIVE_CHECKPOINT_STATUSES.has(cp.status) ||
      (cp.runId === null && cp.ordinalWithinScope === 0 && cp.status === "ready") ||
      String(cp.id) === anchors.latestReadyCheckpointId ||
      visibleCheckpointIds.has(String(cp.id)) ||
      (cp.runId != null && retainedRunIds.has(String(cp.runId))) ||
      (cp.nodeId != null && retainedNodeIds.has(String(cp.nodeId))),
  );

  const checkpointScopes =
    projection.checkpointScopes === undefined
      ? undefined
      : (() => {
          const retainedScopeIds = new Set<string>(visibleScopeIds);
          for (const cp of checkpoints)
            if (cp.scopeId != null) retainedScopeIds.add(String(cp.scopeId));
          const scopeById = new Map<string, (typeof projection.checkpointScopes)[number]>();
          for (const scope of projection.checkpointScopes) {
            scopeById.set(String(scope.id), scope);
            if (
              (scope.runId != null && retainedRunIds.has(String(scope.runId))) ||
              (scope.nodeId != null && retainedNodeIds.has(String(scope.nodeId)))
            ) {
              retainedScopeIds.add(String(scope.id));
            }
          }
          closeParentIds(retainedScopeIds, scopeById, (scope) => scope.parentScopeId);
          return projection.checkpointScopes.filter((scope) =>
            retainedScopeIds.has(String(scope.id)),
          );
        })();

  const isPermanentHandoff = (
    handoff: OrchestrationV2ThreadProjection["contextHandoffs"][number],
  ) =>
    handoff.status === "pending" ||
    (handoff.status === "ready" && String(handoff.id) === anchors.latestReadyHandoffId);
  const contextHandoffs = (projection.contextHandoffs ?? [])
    .filter((handoff) => isPermanentHandoff(handoff) || visibleHandoffIds.has(String(handoff.id)))
    .map((handoff) =>
      !stripCohortDetails || isPermanentHandoff(handoff)
        ? handoff
        : { ...handoff, summaryText: "", detailInTurnItem: true as const },
    );
  const retainedHandoffIds = new Set(contextHandoffs.map((h) => String(h.id)));
  const retainedTransferIds = new Set(
    contextHandoffs.flatMap((h) => (h.transferId != null ? [String(h.transferId)] : [])),
  );

  const contextTransfers =
    projection.contextTransfers === undefined
      ? undefined
      : projection.contextTransfers.filter((transfer) => {
          if (
            transfer.status === undefined ||
            ACTIVE_TRANSFER_STATUSES.has(transfer.status) ||
            retainedTransferIds.has(String(transfer.id)) ||
            (transfer.targetRunId != null && retainedRunIds.has(String(transfer.targetRunId)))
          ) {
            return true;
          }
          const res = transfer.resolution;
          return (
            res != null &&
            "contextHandoffId" in res &&
            retainedHandoffIds.has(String(res.contextHandoffId))
          );
        });

  return {
    ...projection,
    runs,
    attempts,
    nodes,
    subagents,
    providerTurns,
    runtimeRequests,
    plans,
    checkpoints,
    ...(checkpointScopes === undefined ? {} : { checkpointScopes }),
    contextHandoffs,
    ...(contextTransfers === undefined ? {} : { contextTransfers }),
  };
}
