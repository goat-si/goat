// Moved to @goat2/client (Cut 3E): pull-request-composer-trigger; v1 callers keep this path.
export * from "@goat2/client/pull-request-composer-trigger";

import type {
  PullRequestActor,
  PullRequestCapabilities,
  PullRequestFilterOptions,
  PullRequestReferenceCandidate,
} from "@goat/contracts";
import type {
  PullRequestActorFields,
  PullRequestCompletion as ClientPullRequestCompletion,
  PullRequestCompletionSupport as ClientPullRequestCompletionSupport,
  PullRequestReferenceFields,
} from "@goat2/client/pull-request-composer-trigger";

/** v1 callers keep the contract types. */
export type PullRequestCompletion = ClientPullRequestCompletion<
  PullRequestActor,
  PullRequestReferenceCandidate
>;
export type PullRequestCompletionSupport = Pick<
  PullRequestCapabilities,
  "mentions" | "referenceSigils"
>;

type Assert<T extends true> = T;
export type ContractFitsClient = Assert<
  [
    PullRequestCompletionSupport,
    PullRequestActor,
    PullRequestReferenceCandidate,
    PullRequestFilterOptions["authors"],
  ] extends [
    ClientPullRequestCompletionSupport,
    PullRequestActorFields,
    PullRequestReferenceFields,
    ReadonlyArray<PullRequestActorFields>,
  ]
    ? true
    : false
>;
