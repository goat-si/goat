import { type ThreadWorkspaceStatus } from "@goat2/contracts";
import "../../i18n/groups/threadView.ts";

/** A thread's worktree that is gone, cleaned up, or back without its setup, and the ways forward. */
export function threadWorkspaceNeedsAttention(status: ThreadWorkspaceStatus | null | undefined) {
  return (
    status != null &&
    (status.state === "cleaned" || status.state === "missing" || status.setupIncomplete === true)
  );
}

