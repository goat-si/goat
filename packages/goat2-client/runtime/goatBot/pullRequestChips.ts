import { CHANNEL_BOT_ROW_PULL_REQUESTS, type ThreadPullRequestLink } from "@goat2/contracts";

/** Links already present in the worker's shell, including shells paired from another host. */
export function botWorkerPullRequests(links: ReadonlyArray<ThreadPullRequestLink>) {
  const visible = links.filter((link) => link.source !== "stack-dismissed");
  const pullRequests = visible.slice(0, CHANNEL_BOT_ROW_PULL_REQUESTS).map((link) => ({
    repository: link.repository,
    number: link.number,
    watching: link.watch !== undefined,
    ...(link.snapshot === null ? {} : { state: link.snapshot.state }),
  }));
  return { pullRequests, pullRequestsOmitted: Math.max(0, visible.length - pullRequests.length) };
}
