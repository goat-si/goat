import type { PullRequestSummary, ThreadPullRequestStatus } from "@goat2/contracts-rs";
import type { HostClient } from "../../../../host/client.ts";
import { findThreadCard } from "../../../../host/threadIdentity.ts";
import { pullRequestKey, summaryToRef } from "./forgePrIdentity.ts";

/** Reads the current branch recorded on a thread's workspace card, if available. */
export function resolveThreadCurrentBranch(
  client: HostClient | null,
  threadId: string | null | undefined,
): string | null {
  if (!client || !threadId || typeof client.getSnapshot !== "function") return null;
  const branch = findThreadCard(client.getSnapshot().state.cards, threadId)?.workspace?.branch;
  return typeof branch === "string" && branch.trim().length > 0 ? branch.trim() : null;
}

/**
 * Merges `status.pullRequests` and `status.pullRequest` (deduplicated by `pullRequestKey`),
 * placing the PR matching `currentBranch` first when present, otherwise keeping `status.pullRequest` first.
 */
export function resolveThreadPullRequests(
  status: ThreadPullRequestStatus,
  currentBranch?: string | null,
): PullRequestSummary[] {
  const ordered: PullRequestSummary[] = [];
  const seen = new Set<string>();
  const append = (summary: PullRequestSummary | null | undefined) => {
    if (!summary) return;
    const key = pullRequestKey(summaryToRef(summary));
    if (seen.has(key)) return;
    seen.add(key);
    ordered.push(summary);
  };

  if (status.pullRequest) {
    append(status.pullRequest);
  }
  if (status.pullRequests) {
    for (const summary of status.pullRequests) {
      append(summary);
    }
  }

  const trimmedBranch = currentBranch?.trim() ?? "";
  if (trimmedBranch.length > 0 && ordered.length > 1) {
    const branchIndex = ordered.findIndex((pr) => pr.headBranch === trimmedBranch);
    if (branchIndex > 0) {
      const matched = ordered[branchIndex];
      if (matched) {
        ordered.splice(branchIndex, 1);
        ordered.unshift(matched);
      }
    }
  }
  return ordered;
}

