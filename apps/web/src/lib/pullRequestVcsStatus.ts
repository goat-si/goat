// Seam (lane F, wp8 / thread sidebar): replaces v1 packages/client-runtime/src/state/pullRequests.ts @916b5cc. The sidebar's status indicators need pullRequestDetailToVcsStatus, copied verbatim (pullRequests.ts:239-252); the PR query atoms live in the shell's state/pullRequests.ts (Part 13 P13-3 dropped this file's unread re-export of it).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { PullRequestDetail, PullRequestSummary, VcsStatusResult } from "@goat2/contracts";

export function pullRequestDetailToVcsStatus(
  detail: PullRequestDetail | PullRequestSummary,
): NonNullable<VcsStatusResult["pr"]> {
  return {
    number: detail.number,
    title: detail.title,
    url: detail.url,
    baseRef: detail.baseBranch,
    headRef: detail.headBranch,
    state: detail.state,
    ...(detail.isDraft === true ? { isDraft: true } : {}),
    updatedAt: detail.updatedAt,
  };
}
