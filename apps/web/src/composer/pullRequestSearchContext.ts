import type { ThreadCard } from "@goat2/contracts-rs";
import { effectiveThreadCwd } from "../host/threadCwd.ts";

// Repository for # pull-request search: the thread's effective directory (host resolver), else the new-thread target.
export function pullRequestSearchContext(card: ThreadCard | null | undefined, newThreadCwd: string | null) {
  return {
    pullRequestCwd: effectiveThreadCwd(card) ?? newThreadCwd,
    remoteThread: card?.machine !== undefined,
  };
}
