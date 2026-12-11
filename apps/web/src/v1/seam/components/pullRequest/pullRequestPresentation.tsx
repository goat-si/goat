// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/components/pullRequest/pullRequestPresentation.tsx @916b5cc. The sidebar's PR badge only needs resolvePullRequestState, copied verbatim (pullRequestPresentation.tsx:118-124); the rest of the file is the PR panel, which needs v1's PR detail/list logic and source-control clients.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { PullRequestState } from "@goat2/contracts";
import {
  PULL_REQUEST_STATE_PRESENTATION,
  type PullRequestStatePresentation,
} from "../../../components/pullRequest/pullRequestIcons";

export function resolvePullRequestState(input: {
  readonly state: PullRequestState;
  readonly isDraft: boolean;
}): PullRequestStatePresentation {
  const key = input.state === "open" && input.isDraft ? "draft" : input.state;
  return PULL_REQUEST_STATE_PRESENTATION[key];
}
