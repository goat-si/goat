// A thread's pull request links without the ones the person dismissed from its stack (kept as tombstones so a sync
// does not add them back). Same rule and output as GOAT 1's visibleThreadPullRequests in
// packages/v1/shared/src/threadPullRequests.ts, kept local so the seam does not reach into packages/v1.
import type { ThreadPullRequestLink } from "@goat/contracts";

export function visibleThreadPullRequests(
  links: ReadonlyArray<ThreadPullRequestLink>,
): ReadonlyArray<ThreadPullRequestLink> {
  return links.filter((link) => link.source !== "stack-dismissed");
}
