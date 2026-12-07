// The phone's adapter over the shared queue fold (@goat2/client queueTracker / queueFold): its input drafts carry
// Effect DateTime timestamps and v1 attachments, so the drafts, the factory and the time parsing stay here.
import type { ChatAttachment } from "@goat/contracts";
import {
  applyQueueFoldLine,
  applyQueueTrackerLine as applySharedQueueTrackerLine,
  collectPendingQueuedInputIds,
  createQueueTracker,
  emptyFold,
  resolveCaughtUpFoldSeq,
  seedQueueTrackerFromFold as seedSharedQueueTrackerFromFold,
  type QueueTracker,
} from "@goat2/client";
import { isKnownTurnItem, type Fold, type LogLine, type QueuedInput } from "@goat2/contracts-rs";
import * as DateTime from "effect/DateTime";

export { collectPendingQueuedInputIds, emptyFold, resolveCaughtUpFoldSeq };

export interface Goat2InputDraft {
  readonly seq: number;
  readonly inputId: string;
  readonly clientRequestId: string;
  text: string;
  readonly at: DateTime.Utc;
  readonly fromKind: string;
  readonly childThreadId?: string;
  readonly isChildWake: boolean;
  readonly childWakeStatus?: string;
  readonly createdBy: string;
  readonly creationSource: string;
  readonly senderThreadId?: string;
  readonly attachments: Array<ChatAttachment>;
  cancelled: boolean;
  held: boolean;
  runId: string | null;
  readAt: DateTime.Utc | null;
  deliveredAs?: "turn" | "steer";
}

export interface Goat2QueueInputFactory {
  readonly fromQueuedInput: (q: QueuedInput, at: DateTime.Utc, seq: number) => Goat2InputDraft;
  readonly fromAcceptedLine: (
    line: Extract<LogLine, { readonly type: "input.accepted" }>,
    at: DateTime.Utc,
  ) => Goat2InputDraft;
}

export type Goat2QueueTracker = QueueTracker;

export const createGoat2QueueTracker = (): Goat2QueueTracker => createQueueTracker();

const parseFoldTime = (value: string): DateTime.Utc | null => {
  try {
    return DateTime.makeUnsafe(value);
  } catch {
    return null;
  }
};

export function seedQueueTrackerFromFold(
  tracker: Goat2QueueTracker,
  fold: Fold,
  inputs: Map<string, Goat2InputDraft>,
  at: DateTime.Utc,
  seq: number,
  factory: Goat2QueueInputFactory,
): void {
  seedSharedQueueTrackerFromFold(tracker, fold, inputs, at, seq, factory, parseFoldTime);
}

export function applyQueueTrackerLine(
  tracker: Goat2QueueTracker,
  line: LogLine,
  inputs: Map<string, Goat2InputDraft>,
  currentRunId: string | null,
  hasPendingRequest: (requestId: string) => boolean,
  at: DateTime.Utc,
  factory: Goat2QueueInputFactory,
): void {
  applySharedQueueTrackerLine(tracker, line, inputs, currentRunId, hasPendingRequest, at, factory, parseFoldTime);
}

/**
 * Computes the current waiting queued input IDs in host `pending` order for a GOAT 2 thread state
 * (used by `threadMethod.ts` to keep `recordGoat2ThreadQueue` in sync for `reorder_queued`).
 *
 * Intentionally keeps `isChildWake: false` here: the host's `queue_policy.rs` requires
 * `reorder_queued` payloads to keep child-completion wake IDs at their exact indices in `pending`,
 * so `computeReorderedQueue` needs them present in their host slots.
 */
export function deriveGoat2PendingQueueIds(state: {
  readonly checkpointFold: Fold | null;
  readonly checkpointFoldSeq?: number | null | undefined;
  readonly cursor?: { readonly seq: number } | null | undefined;
  readonly lines: ReadonlyArray<LogLine>;
}): Array<string> {
  const caughtUpFoldSeq = resolveCaughtUpFoldSeq(state);
  const tracker = createGoat2QueueTracker();
  const inputs = new Map<string, Goat2InputDraft>();
  const pendingRequests = new Set<string>();
  const coveredUserInputIds = new Set<string>();
  const epoch = DateTime.makeUnsafe("1970-01-01T00:00:00.000Z");
  const factory: Goat2QueueInputFactory = {
    fromQueuedInput: (q, at, seq) => ({
      seq,
      inputId: q.inputId,
      clientRequestId: "",
      text: q.text,
      at,
      fromKind: q.source.kind,
      isChildWake: false,
      createdBy: q.createdBy ?? "user",
      creationSource: q.creationSource ?? "web",
      attachments: [],
      cancelled: false,
      held: false,
      runId: null,
      readAt: null,
    }),
    fromAcceptedLine: (line, at) => ({
      seq: line.seq,
      inputId: line.inputId,
      clientRequestId: line.clientRequestId,
      text: line.text,
      at,
      fromKind: line.from.kind,
      isChildWake: false,
      createdBy: line.createdBy ?? "user",
      creationSource: line.creationSource ?? "web",
      attachments: [],
      cancelled: false,
      held: false,
      runId: null,
      readAt: null,
    }),
  };

  let currentRunId: string | null = null;
  let caughtUpFoldApplied = false;
  const applyCaughtUpFold = () => {
    if (caughtUpFoldApplied || state.checkpointFold === null) return;
    caughtUpFoldApplied = true;
    currentRunId = state.checkpointFold.activeRunId;
    pendingRequests.clear();
    for (const req of state.checkpointFold.openRequests) pendingRequests.add(req.requestId);
    seedQueueTrackerFromFold(
      tracker,
      state.checkpointFold,
      inputs,
      epoch,
      caughtUpFoldSeq ?? 0,
      factory,
    );
  };

  for (const line of state.lines) {
    if (caughtUpFoldSeq !== null && !caughtUpFoldApplied && line.seq > caughtUpFoldSeq) {
      applyCaughtUpFold();
    }
    if (line.type === "checkpoint") {
      currentRunId = line.fold.activeRunId;
      pendingRequests.clear();
      for (const req of line.fold.openRequests) pendingRequests.add(req.requestId);
    } else if (line.type === "request.opened") {
      pendingRequests.add(line.requestId);
    } else if (line.type === "request.resolved") {
      pendingRequests.delete(line.requestId);
    } else if (
      line.type === "item.completed" &&
      isKnownTurnItem(line.item) &&
      line.item.type === "user_message"
    ) {
      coveredUserInputIds.add(line.item.messageId);
      coveredUserInputIds.add(line.item.id);
    }

    const prevRunId = currentRunId;
    if (line.type === "run.started") currentRunId = line.runId;
    applyQueueTrackerLine(
      tracker,
      line,
      inputs,
      line.type === "run.finished" ? prevRunId : currentRunId,
      (requestId) => pendingRequests.has(requestId),
      epoch,
      factory,
    );
    if (line.type === "run.finished" && currentRunId === line.runId) currentRunId = null;
  }

  if (caughtUpFoldSeq !== null && !caughtUpFoldApplied) {
    applyCaughtUpFold();
  }

  return collectPendingQueuedInputIds(tracker, inputs, coveredUserInputIds);
}

/** Updates a retained `Fold` when an older line is evicted by the in-memory line cap. */
export const applyEvictedQueueFoldLine = (fold: Fold, line: LogLine): Fold => applyQueueFoldLine(fold, line);
