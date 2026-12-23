// The v1 contract types (PullRequestActor, PullRequestReferenceCandidate, PullRequestCapabilities,
// PullRequestFilterOptions) as far as these helpers read them; the v1 shim
// (packages/shared/src/pullRequestComposerTrigger.ts) checks the contract types still fit them.
export type PullRequestReferenceSigil = "#" | "!";
