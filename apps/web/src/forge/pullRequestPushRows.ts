// Keeps the Pull Requests list rows current from `pull_request_changed` pushes without refetching every list,
// so loaded-more pages and their cursors survive a CI check or state change on one PR.
import { useEffect, type Dispatch, type SetStateAction } from "react";
import type { PullRequestSummary } from "@goat2/contracts-rs";
import type { ForgePort } from "./forgePort.ts";
import { pullRequestKey, summaryToRef } from "./forgeThreadPullRequests.ts";
import type { ListedPullRequest } from "./pullRequestsScreen.logic.ts";

function summaryTimes(summary: PullRequestSummary): readonly [number, number] {
  const synced = Date.parse(summary.syncedAt);
  const updated = Date.parse(summary.updatedAt ?? summary.syncedAt);
  return [Number.isFinite(updated) ? updated : 0, Number.isFinite(synced) ? synced : 0];
}

/** Replaces the listed summary with a pushed one for the same PR unless the push is older; unchanged rows keep identity. */
export function mergePushedPullRequestSummary(
  entries: ReadonlyArray<ListedPullRequest>,
  summary: PullRequestSummary,
): ReadonlyArray<ListedPullRequest> {
  const key = pullRequestKey(summaryToRef(summary));
  const index = entries.findIndex((entry) => entry.key === key);
  const current = entries[index];
  if (current === undefined) return entries;
  const [pushedUpdated, pushedSynced] = summaryTimes(summary);
  const [currentUpdated, currentSynced] = summaryTimes(current.summary);
  if (pushedUpdated < currentUpdated || (pushedUpdated === currentUpdated && pushedSynced < currentSynced)) return entries;
  const next = [...entries];
  next[index] = { ...current, summary };
  return next;
}

export function usePullRequestPushRows(
  port: ForgePort,
  setEntries: Dispatch<SetStateAction<ReadonlyArray<ListedPullRequest>>>,
): void {
  // ratchet-allow react-effect-hooks -- subscribes to the port's pull_request_changed feed to patch listed rows in place
  useEffect(() => {
    if (!port.subscribePullRequestChanges) return undefined;
    return port.subscribePullRequestChanges((detail) => {
      setEntries((previous) => mergePushedPullRequestSummary(previous, detail.summary));
    });
  }, [port, setEntries]);
}
