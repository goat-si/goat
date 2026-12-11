import {
  type ChatAttachment,
  isCompactionCommandMessage,
  type OrchestrationV2ProjectedTurnItem,
  type OrchestrationV2ProviderCapabilities,
  type RunId,
  type ThreadId,
} from "@goat2/contracts";
import { copySorted } from "@goat2/shared/Array";

import { compactionBlocksSteering } from "./composerDispatch.ts";
import type { ThreadStructure } from "./models.ts";

type Projection = ThreadStructure;
type Run = Projection["runs"][number];
type Message = Projection["messages"][number];
type ProviderSession = Projection["providerSessions"][number];

const ACTIVE_RUN_STATUSES = new Set<Run["status"]>(["preparing", "starting", "running", "waiting"]);
const MERGE_BACK_RUN_STATUSES = new Set<Run["status"]>(["waiting", "completed"]);
const MERGE_BACK_BLOCKING_RUN_STATUSES = new Set<Run["status"]>([
  "preparing",
  "starting",
  "running",
]);

export interface QueuedThreadRun {
  readonly run: Run;
  readonly text: string;
  readonly attachments: ReadonlyArray<ChatAttachment>;
  readonly messageId: Message["id"];
  readonly message: Message | undefined;
  readonly context?: Message["context"];
}

export interface ThreadQueueWorkflowState {
  readonly activeRun: Run | null;
  readonly queuedRuns: ReadonlyArray<QueuedThreadRun>;
  readonly isHeld: boolean;
  readonly canReorder: boolean;
  readonly canPromoteToSteer: boolean;
  readonly canSendNow: boolean;
}

export function resolveActiveThreadRun(projection: Pick<Projection, "runs">): Run | null {
  return projection.runs.findLast((run) => ACTIVE_RUN_STATUSES.has(run.status)) ?? null;
}

/**
 * A successfully finished provider turn remains in `waiting` while its
 * checkpoint is captured. Keep that newest turn available for merge-back
 * instead of falling through to an older fully checkpointed run.
 */
export function resolveLatestMergeBackRun(projection: Projection): Run | null {
  const latestProviderFinishedRun = projection.runs.reduce<Run | null>(
    (latest, run) =>
      MERGE_BACK_RUN_STATUSES.has(run.status) && (latest === null || run.ordinal > latest.ordinal)
        ? run
        : latest,
    null,
  );
  if (latestProviderFinishedRun === null) return null;

  const hasNewerActiveRun = projection.runs.some(
    (run) =>
      run.ordinal > latestProviderFinishedRun.ordinal &&
      MERGE_BACK_BLOCKING_RUN_STATUSES.has(run.status),
  );
  return hasNewerActiveRun ? null : latestProviderFinishedRun;
}

function resolveThreadProviderSession(projection: Projection): ProviderSession | null {
  const activeRun = resolveActiveThreadRun(projection);
  const providerThreadId = activeRun?.providerThreadId ?? projection.thread.activeProviderThreadId;
  const activeProviderThread =
    providerThreadId === null
      ? null
      : (projection.providerThreads.find((thread) => thread.id === providerThreadId) ?? null);
  const attachedProviderThread =
    activeProviderThread ??
    projection.providerThreads.find(
      (thread) => thread.appThreadId === projection.thread.id && thread.providerSessionId !== null,
    ) ??
    null;
  const sessionId = attachedProviderThread?.providerSessionId ?? null;
  if (sessionId !== null) {
    return projection.providerSessions.find((session) => session.id === sessionId) ?? null;
  }
  return (
    projection.providerSessions.findLast(
      (session) => session.status !== "stopped" && session.status !== "error",
    ) ?? null
  );
}

export function threadSteersDuringCompaction(projection: Projection | null | undefined): boolean {
  if (projection == null) return false;
  return (
    resolveThreadProviderSession(projection)?.capabilities.turns.activeSteeringDuringCompaction ===
    true
  );
}

/** The server rejects a steer into a run that Stop has reached, though the run still reads as running. */
export function runStopRequested(
  projection: Pick<Projection, "turnItems"> | null | undefined,
  runId: Run["id"] | null | undefined,
): boolean {
  if (projection == null || runId == null) return false;
  return projection.turnItems.some(
    (item) => item.runId === runId && item.type === "run_interrupt_request",
  );
}

function supportsSteering(turns: OrchestrationV2ProviderCapabilities["turns"]): boolean {
  return (
    turns.supportsActiveSteering ||
    (turns.supportsInterrupt && turns.supportsSteeringByInterruptRestart)
  );
}

export function threadCanSteer(
  projection: Projection | null,
  input: {
    readonly compactCommandIsActive: boolean;
    readonly compactionRunning: boolean;
    readonly activeRunId: Run["id"] | null | undefined;
  },
): boolean {
  if (runStopRequested(projection, input.activeRunId)) return false;
  const turns = projection && resolveThreadProviderSession(projection)?.capabilities.turns;
  // A steer submitted before the session attaches can wait for its provider turn.
  if (turns && !supportsSteering(turns)) return false;
  return !compactionBlocksSteering({
    compactCommandIsActive: input.compactCommandIsActive,
    compactionRunning: input.compactionRunning,
    steersDuringCompaction: turns?.activeSteeringDuringCompaction === true,
    run: projection?.runs.find((run) => run.id === input.activeRunId),
    messages: projection?.messages,
  });
}

export function threadSupportsProviderHandoff(projection: Projection | null | undefined): boolean {
  if (projection == null) return false;
  const session = resolveThreadProviderSession(projection);
  if (session !== null) {
    return session.capabilities.sessions.supportsProviderSwitchingViaHandoff;
  }
  if (resolveActiveThreadRun(projection) !== null) return false;
  if (projection.thread.historyOrigin === "v1_import" || projection.runs.length === 0) return true;

  // Detaching a stopped session removes it from the projection, but its native
  // provider thread remains available for the next turn's portable handoff.
  return projection.providerThreads.some(
    (thread) =>
      thread.id === projection.thread.activeProviderThreadId &&
      thread.appThreadId === projection.thread.id &&
      thread.providerInstanceId === projection.thread.modelSelection.instanceId &&
      thread.nativeThreadRef !== null,
  );
}

export function getUserQueuedThreadRuns(
  projection: Pick<Projection, "runs" | "messages">,
): ReadonlyArray<Run> {
  if (!projection.runs.some((run) => run.status === "queued")) return [];

  const automaticCompletionMessageIds = new Set(
    projection.messages
      .filter(
        (message) =>
          message.delegatedCompletion !== undefined || message.notification !== undefined,
      )
      .map((message) => message.id),
  );
  return projection.runs.filter(
    (run) => run.status === "queued" && !automaticCompletionMessageIds.has(run.userMessageId),
  );
}

export function deriveThreadQueueWorkflowState(projection: Projection): ThreadQueueWorkflowState {
  const activeRun = resolveActiveThreadRun(projection);
  const session = resolveThreadProviderSession(projection);
  const capabilities = session?.capabilities.turns;
  const canSteer = capabilities !== undefined && supportsSteering(capabilities);
  const activeMessage = projection.messages.find(
    (message) => message.id === activeRun?.userMessageId,
  );
  const promoteSkipsCompaction =
    activeMessage !== undefined && isCompactionCommandMessage(activeMessage);
  const hasSteerableProviderTurn =
    activeRun?.status === "running" &&
    activeRun.activeAttemptId !== null &&
    projection.providerTurns.some(
      (turn) => turn.runAttemptId === activeRun.activeAttemptId && turn.status === "running",
    );
  const queuedRuns = copySorted(
    getUserQueuedThreadRuns(projection),
    (left, right) =>
      (left.queuePosition ?? left.ordinal) - (right.queuePosition ?? right.ordinal) ||
      left.ordinal - right.ordinal,
  ).map((run) => {
    const message = projection.messages.find((candidate) => candidate.id === run.userMessageId);
    return {
      run,
      // A queued guest message shows the guest's words; the agent still gets the attributed text.
      text: message?.context?.guest?.text ?? message?.text ?? "Queued message",
      attachments: message?.attachments ?? [],
      messageId: run.userMessageId,
      message,
      ...(message?.context ? { context: message.context } : {}),
    };
  });

  return {
    activeRun,
    queuedRuns,
    isHeld: projection.runs.some((run) => run.status === "queued" && run.queueHeld === true),
    canReorder: capabilities?.supportsQueuedMessages === true,
    canSendNow:
      activeRun === null &&
      projection.thread.archivedAt == null &&
      projection.thread.deletedAt == null,
    canPromoteToSteer: promoteSkipsCompaction || (hasSteerableProviderTurn && canSteer),
  };
}

/**
 * The status a reply's badge names, if any: an interrupted reply says so wherever it sits in its
 * turn, and any other unfinished reply only in the meta row that closes the turn.
 */
export function assistantReplyStatusBadge(
  projectedItem: OrchestrationV2ProjectedTurnItem | undefined,
  inMetaRow: boolean,
): string | null {
  const status = projectedItem?.item.status;
  if (status === undefined || status === "completed") return null;
  return inMetaRow || status === "interrupted" ? status : null;
}

export function canForkProjectedAssistantItem(input: {
  readonly projectedItem: OrchestrationV2ProjectedTurnItem;
  readonly capabilities?: OrchestrationV2ProviderCapabilities | undefined;
}): boolean {
  const item = input.projectedItem.item;
  if (item.type !== "assistant_message" || item.runId === null || item.status !== "completed") {
    return false;
  }
  if (input.capabilities === undefined) {
    // Historical and inherited rows may outlive their provider-session record.
    // Keep the portable server-side fallback available when capability evidence
    // is absent; a known incapable provider is rejected below.
    return true;
  }
  const capabilities = input.capabilities;
  const canForkNatively =
    capabilities.threads.canForkThread &&
    capabilities.threads.canForkFromTurn &&
    capabilities.identity.nativeThreadIds === "strong";
  return canForkNatively || capabilities.context.supportsFullThreadHandoff;
}

export function canDetachThreadProviderSession(projection: Projection): boolean {
  const session = resolveThreadProviderSession(projection);
  return session !== null && session.status !== "stopped" && session.status !== "error";
}
export interface ThreadForkAvailability {
  readonly canFork: boolean;
  readonly canForkIntoWorktree: boolean;
  /** Selects the label "Fork thread in same worktree". */
  readonly inWorktree: boolean;
  /** Why the fork entry is disabled; null when it is offered. */
  readonly reason: string | null;
}

/** Advisory: what the fork entry points offer for a thread. The server decides. */
export function threadForkAvailability(input: {
  readonly thread: {
    readonly sideChatOf?: ThreadId | null;
    readonly latestRunId: RunId | null;
    readonly worktreePath: string | null;
  };
  readonly capabilities: { readonly threadForkWorkspace?: boolean };
  /** Null when the client does not know the project's state. */
  readonly project: { readonly isGitRepository: boolean; readonly isScratch: boolean } | null;
  readonly cloud: boolean;
  readonly viaHubProxy: boolean;
}): ThreadForkAvailability {
  const inWorktree = input.thread.worktreePath !== null;
  const unavailable = (reason: string): ThreadForkAvailability => ({
    canFork: false,
    canForkIntoWorktree: false,
    inWorktree,
    reason,
  });
  if (input.thread.sideChatOf != null) return unavailable("A side chat cannot be forked.");
  if (input.thread.latestRunId === null) {
    return unavailable("This thread has no turn to fork from yet.");
  }
  const serverForks = input.capabilities.threadForkWorkspace === true;
  // The hub admits orchestration.forkThread but never a raw thread.fork.
  if (!serverForks && input.viaHubProxy)
    return unavailable("Update this server to fork from here.");
  return {
    canFork: true,
    canForkIntoWorktree:
      serverForks &&
      !input.cloud &&
      (input.project === null || (input.project.isGitRepository && !input.project.isScratch)),
    inWorktree,
    reason: null,
  };
}
