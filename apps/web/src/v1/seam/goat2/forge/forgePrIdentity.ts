import type { PullRequestRef, PullRequestSummary } from "@goat2/contracts-rs";

export function pullRequestKey(ref: PullRequestRef): string {
  return `${ref.host.toLowerCase()}/${ref.repository.toLowerCase()}#${ref.number}`;
}

export function summaryToRef(summary: PullRequestSummary): PullRequestRef {
  return { host: summary.host, repository: summary.repository, number: summary.number };
}
