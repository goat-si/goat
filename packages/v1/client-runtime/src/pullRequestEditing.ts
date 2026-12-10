import type { PullRequestDetail, PullRequestReviewThread } from "@goat/contracts";

// Moved to @goat2/client (Cut 3D): v1 callers keep this path.
export * from "@goat2/client/pull-request-editing";

// Only v1's tests call this one; it stays here so @goat2/client gains no unwired export.
export function canResolvePullRequestThread(
  detail: Pick<PullRequestDetail, "viewerPermissions">,
  thread: Pick<PullRequestReviewThread, "canResolve">,
): boolean {
  return detail.viewerPermissions.resolve && thread.canResolve !== false;
}
