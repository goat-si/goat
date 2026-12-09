// Pure pull request identity and thread-status helpers shared by the ForgePort and its consumers
// (moved out of forgePort.ts, which re-exports them, to keep that file under the code-size budget).
import type {
  PullRequestDetail,
  PullRequestRef,
  PullRequestSummary,
  ThreadCardPullRequest,
  ThreadPullRequestStatus,
} from "@goat2/contracts-rs";

export function pullRequestKey(ref: PullRequestRef): string {
  return `${ref.host.toLowerCase()}/${ref.repository.toLowerCase()}#${ref.number}`;
}

export function summaryToRef(summary: PullRequestSummary): PullRequestRef {
  return { host: summary.host, repository: summary.repository, number: summary.number };
}

/**
 * A thread card's linked pull requests as a thread status, newest link first, with the newest open one as primary
 * (the host's primary rule). Current hosts already send the card newest first; an older host sends link order, so the
 * list is sorted by `linkedAt` when every entry has one and kept as sent otherwise. Links made in the same second tie
 * (`linkedAt` has whole seconds) and keep the host's order: the sort is stable.
 */
export function threadCardPullRequestStatus(
  cardPullRequests: ReadonlyArray<ThreadCardPullRequest> | undefined,
): Pick<ThreadPullRequestStatus, "pullRequest" | "pullRequests"> {
  const summaries: PullRequestSummary[] = (cardPullRequests ?? []).map((pr) => ({
    ...pr,
    updatedAt: pr.updatedAt ?? null,
    syncedAt: pr.updatedAt ?? "",
  }));
  const linkedAt = (cardPullRequests ?? []).map((pr) => (pr.linkedAt ? Date.parse(pr.linkedAt) : Number.NaN));
  const ordered = linkedAt.every((time) => Number.isFinite(time))
    ? summaries
        .map((summary, index) => ({ summary, time: linkedAt[index] ?? 0 }))
        .sort((left, right) => right.time - left.time)
        .map((entry) => entry.summary)
    : summaries;
  return {
    pullRequest: ordered.find((pr) => pr.state === "open") ?? ordered[0] ?? null,
    pullRequests: ordered,
  };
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
