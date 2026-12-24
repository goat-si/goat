// Seam (lane P3-D): replaces v1 packages/client-runtime/src/state/review.ts @916b5ccc1b2. Lifted files read only the
// scope table and its key type, copied verbatim (:24-30); the review atoms are GOAT 2's (seam state/review.ts).
// GOAT 2 adds `pr` (C-3b): the thread's linked pull request, a commit range like the branch one (host DiffScope::Pr).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ReviewDiffPreviewSourceKind } from "@goat2/contracts";
import { uiText } from "./uiText.ts";

export const GIT_REVIEW_SCOPES = {
  branch: { sourceKind: "branch-range", agentTitle: "Changes", get title() { return uiText("appError.scopeChanges"); } },
  uncommitted: { sourceKind: "working-tree", agentTitle: "Uncommitted", get title() { return uiText("appError.scopeUncommitted"); } },
  staged: { sourceKind: "staged", agentTitle: "Staged", get title() { return uiText("appError.scopeStaged"); } },
  unstaged: { sourceKind: "unstaged", agentTitle: "Unstaged", get title() { return uiText("appError.scopeUnstaged"); } },
  pr: { sourceKind: "branch-range", agentTitle: "Pull request", get title() { return uiText("rightPanel.pullRequest"); } },
} as const satisfies Record<string, { sourceKind: ReviewDiffPreviewSourceKind; agentTitle: string; title: string }>;
export type GitReviewScope = keyof typeof GIT_REVIEW_SCOPES;
