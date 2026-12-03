import type { ThreadCard } from "@goat2/contracts-rs";
import { effectiveThreadCwd } from "../host/threadCwd.ts";

// Repository for # pull-request search: an existing thread uses only its own effective directory
// (never falling back to the new-thread draft root while a worktree is preparing or failed).
export function pullRequestSearchContext(card: ThreadCard | null | undefined, newThreadCwd: string | null) {
  return {
    pullRequestCwd: card ? effectiveThreadCwd(card) : newThreadCwd,
    remoteThread: card?.machine !== undefined,
  };
}
