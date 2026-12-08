// Pure pull request identity and thread-status helpers shared by the ForgePort and its consumers
// (moved out of forgePort.ts, which re-exports them, to keep that file under the code-size budget).
import type { PullRequestDetail, PullRequestRef, PullRequestSummary, ThreadPullRequestStatus } from "@goat2/contracts-rs";

export function pullRequestKey(ref: PullRequestRef): string {
  return `${ref.host.toLowerCase()}/${ref.repository.toLowerCase()}#${ref.number}`;
}

export function summaryToRef(summary: PullRequestSummary): PullRequestRef {
  return { host: summary.host, repository: summary.repository, number: summary.number };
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

export function mergeSummaryIntoThreadStatus(
  existing: ThreadPullRequestStatus | undefined,
  summary: PullRequestSummary,
  detail?: PullRequestDetail,
): ThreadPullRequestStatus {
  const targetKey = pullRequestKey(summaryToRef(summary));
  if (!existing) {
    return {
      pullRequest: summary,
      pullRequests: [summary],
      ...(detail !== undefined ? { detail } : {}),
    };
  }
  const mergedList = resolveThreadPullRequests(existing).map((item) =>
    pullRequestKey(summaryToRef(item)) === targetKey ? summary : item,
  );
  if (!mergedList.some((item) => pullRequestKey(summaryToRef(item)) === targetKey)) {
    mergedList.push(summary);
  }
  const existingPrimaryKey = existing.pullRequest
    ? pullRequestKey(summaryToRef(existing.pullRequest))
    : null;
  const nextPrimary =
    existingPrimaryKey === null || existingPrimaryKey === targetKey
      ? summary
      : existing.pullRequest;
  const nextDetail =
    detail !== undefined && nextPrimary && pullRequestKey(summaryToRef(nextPrimary)) === targetKey
      ? detail
      : existing.detail;
  return {
    pullRequest: nextPrimary,
    pullRequests: mergedList,
    ...(nextDetail !== undefined ? { detail: nextDetail } : {}),
  };
}
