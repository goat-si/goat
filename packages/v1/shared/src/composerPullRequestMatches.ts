// Moved to @goat2/client (Cut 3E): composer-pull-request-matches; v1 callers keep this path.
export * from "@goat2/client/composer-pull-request-matches";

import type { ThreadPullRequestKey, ThreadPullRequestLink } from "@goat/contracts";
import type { ComposerPullRequestLinkFields } from "@goat2/client/composer-pull-request-matches";

/** v1 callers keep the contract's key fields. */
export interface ComposerPullRequestMatch extends ThreadPullRequestKey {
  readonly projectId: string;
  readonly updatedAt: string;
}

type Assert<T extends true> = T;
export type ContractFitsClient = Assert<
  ThreadPullRequestLink extends ComposerPullRequestLinkFields ? true : false
>;
