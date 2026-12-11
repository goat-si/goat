// How urgent a thread and the threads folded under it read in the sidebar's launch fold. Same rules and output as GOAT 1's
// ownLaunchLift and launchStateOfLift in packages/shared/src/threadLaunchState.ts, kept local so the seam does not
// reach into the lifted v1 packages.

/** Someone has to answer, work continues, or everything is done. */
export type LaunchChildState = "attention" | "working" | "finished";
export type LaunchAttention = "approval" | "input";
/** The most urgent state; "unseen" is finished work the person has not read, which only the sidebar knows. */
export type LaunchLift = LaunchAttention | "working" | "unseen";

export interface LaunchLiftInput {
  readonly hasPendingApprovals: boolean;
  readonly hasPendingUserInput: boolean;
  /** The thread's runtime status; null before it ever ran. */
  readonly runtimeStatus: string | null | undefined;
  readonly pendingBackgroundTaskCount: number;
}

const WORKING_STATUSES: ReadonlySet<string> = new Set(["preparing", "starting", "running", "waiting", "queued"]);

/** A thread's own urgency, raised by a request one of its task.create subagents waits on. */
export function ownLaunchLift(thread: LaunchLiftInput, delegated?: LaunchAttention, unseen = false): LaunchLift | null {
  if (thread.hasPendingApprovals || delegated === "approval") return "approval";
  if (thread.hasPendingUserInput || delegated === "input") return "input";
  const status = thread.runtimeStatus;
  if (status != null && WORKING_STATUSES.has(status)) return "working";
  if (status === "idle" && thread.pendingBackgroundTaskCount > 0) return "working";
  return unseen ? "unseen" : null;
}

export const launchStateOfLift = (lift: LaunchLift | null): LaunchChildState =>
  lift === null || lift === "unseen" ? "finished" : lift === "working" ? "working" : "attention";
