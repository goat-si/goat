// Moved to @goat2/client (Cut 3E): thread-pull-requests; v1 callers keep this path.
export * from "@goat2/client/thread-pull-requests";

import type { ThreadLinkedPullRequest, ThreadPullRequestLink } from "@goat2/contracts";
import type {
  LinkedPullRequestFields,
  ThreadPullRequestLinkFields,
} from "@goat2/client/thread-pull-requests";
type Assert<T extends true> = T;
export type ContractFitsClient = Assert<
  [ThreadPullRequestLink, ThreadLinkedPullRequest] extends [
    ThreadPullRequestLinkFields,
    LinkedPullRequestFields,
  ]
    ? true
    : false
>;
