// Pull request link anchors for the GOAT 2 PR detail surface and Code tab: the one local copy of GOAT 1's
// parsePullRequestAnchor and pullRequestLinkCommit (packages/shared/src/pullRequestAnchor.ts) lives in
// components/pullRequest/pullRequestAnchor.ts, so the seam does not reach into the lifted v1 packages.
export {
  parsePullRequestAnchor,
  pullRequestLinkCommit,
  type PullRequestAnchor,
  type PullRequestAnchorRange,
} from "../components/pullRequest/pullRequestAnchor.ts";
