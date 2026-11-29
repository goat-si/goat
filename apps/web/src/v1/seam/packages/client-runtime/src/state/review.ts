// Seam (lane P3-D): replaces v1 packages/client-runtime/src/state/review.ts @916b5ccc1b2. Lifted files read only the
// scope table and its key type, copied verbatim (:24-30); the review atoms are GOAT 2's (seam state/review.ts).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ReviewDiffPreviewSourceKind } from "@goat/contracts";

export const GIT_REVIEW_SCOPES = {
  branch: { sourceKind: "branch-range", title: "Changes" },
  uncommitted: { sourceKind: "working-tree", title: "Uncommitted" },
  staged: { sourceKind: "staged", title: "Staged" },
  unstaged: { sourceKind: "unstaged", title: "Unstaged" },
} as const satisfies Record<string, { sourceKind: ReviewDiffPreviewSourceKind; title: string }>;
export type GitReviewScope = keyof typeof GIT_REVIEW_SCOPES;
