// The phone's adapter over the shared queue fold (@goat2/client queueTracker / queueFold, a port of the host's
// crates/goat2-thread-store/src/fold.rs that the web folds through too): its input drafts carry Effect DateTime
// timestamps and v1 attachments, so the drafts, the factory and the time parsing stay here.
import type { ChatAttachment } from "@goat2/contracts";
import {
  applyQueueFoldLine,
  createQueueReplay,
  emptyFold,
  pendingQueuedInputs,
  resolveCaughtUpFoldSeq,
} from "@goat2/client/queue-fold";
import {
  applyQueueTrackerLine as applySharedQueueTrackerLine,
  collectPendingQueuedInputIds,
  createQueueTracker,
  seedQueueTrackerFromFold as seedSharedQueueTrackerFromFold,
  type QueueTracker,
} from "@goat2/client/queue-tracker";
import type { Fold, LogLine, QueuedInput, RequestOpened } from "@goat2/contracts-rs";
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

/**
 * Folds one line into the tracker and its drafts. The run in progress and the open resend requests come from the
 * tracker's own fold (as in fold.rs); the two caller arguments for them are kept for the projection's call site.
 */
export function applyQueueTrackerLine(
  tracker: Goat2QueueTracker,
  line: LogLine,
  inputs: Map<string, Goat2InputDraft>,
  _currentRunId: string | null,
  _hasPendingRequest: (requestId: string) => boolean,
  at: DateTime.Utc,
  factory: Goat2QueueInputFactory,
): void {
  applySharedQueueTrackerLine(tracker, line, inputs, at, factory, parseFoldTime);
}

/**
 * The host's pending queue for a GOAT 2 thread state, in host order (actor.rs pending_in: queued inputs not carried
 * by the active run), used by `threadMethod.ts` to keep `recordGoat2ThreadQueue` in sync for `reorder_queued`.
 *
 * It keeps every pending input the host validates a reorder against: admitted starts and child-completion wakes too
 * (the host's `queue_policy.rs` requires `reorder_queued` payloads to keep child wakes at their exact indices).
 */
export function deriveGoat2PendingQueueIds(state: {
  readonly checkpointFold: Fold | null;
  readonly checkpointFoldSeq?: number | null | undefined;
  readonly cursor?: { readonly seq: number } | null | undefined;
  readonly lines: ReadonlyArray<LogLine>;
}): Array<string> {
  const replay = createQueueReplay(state);
  for (const line of state.lines) replay.apply(line);
  return pendingQueuedInputs(replay.finish().fold).map((q) => q.inputId);
}

/** The resend requests the tracker's fold holds open (fold.rs ensure_resend opens one with no request.opened line). */
export const foldResendRequests = (tracker: Goat2QueueTracker): ReadonlyArray<RequestOpened> =>
  tracker.fold.openRequests.filter((r) => r.kind === "resend");

/** Updates a retained `Fold` when an older line is evicted by the in-memory line cap. */
export const applyEvictedQueueFoldLine = (fold: Fold, line: LogLine): Fold => applyQueueFoldLine(fold, line);
