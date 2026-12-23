/**
 * A queued-message edit ends on save, cancel, or when its run leaves the queue.
 * The store owns one watcher per edit, so "run left the queue" is handled exactly
 * once, when the projection reports it, wherever the user is in the app. It also
 * owns the edit's save, because a save outlives the view that started it.
 */
import type { RunId } from "@goat2/contracts";

export interface QueuedRunStatus {
  readonly id: RunId;
  readonly status: string;
}

export { resolveQueuedEditExit, queuedRunEditBlockedReason } from "@goat2/client/queued-run-edit";
