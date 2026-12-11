// The host's pull request wire values (open string unions in @goat2/contracts-rs) narrowed to the closed sets a
// client renders. Shared by the web seam (apps/web/src/v1/seam/state/pullRequests.ts) and the phone
// (packages/v1/client-runtime/src/goat2/prMethods.ts); each keeps its own mapping of the rest of a summary.

/** A state the host may add later reads as open. */
export function normalizePullRequestState(state: string | undefined): "open" | "closed" | "merged" {
  if (state === "closed" || state === "merged") return state;
  return "open";
}

/** A missing or unknown mergeability reads as unknown. */
export function normalizePullRequestMergeability(
  value: string | undefined,
): "mergeable" | "conflicting" | "unknown" {
  if (value === "mergeable" || value === "conflicting") return value;
  return "unknown";
}

/** An unknown review decision is left out. */
export function normalizePullRequestReviewDecision(
  value: string | undefined,
): "approved" | "changes-requested" | "review-required" | undefined {
  if (value === "approved" || value === "changes-requested" || value === "review-required") return value;
  return undefined;
}

/** An unknown rolled-up checks state is left out. */
export function normalizePullRequestChecksState(
  value: string | undefined,
): "passing" | "failing" | "pending" | undefined {
  if (value === "passing" || value === "failing" || value === "pending") return value;
  return undefined;
}

export type PullRequestCheckStatusKnown =
  | "pending"
  | "action-required"
  | "success"
  | "failure"
  | "skipped"
  | "neutral"
  | "cancelled";

/**
 * A check status the client does not know (one a newer host added) reads as neutral. The host already maps forge
 * states into this set (unfinished runs arrive as pending), and GOAT 1's GitHub mapper likewise defaults a
 * conclusion it does not know to neutral (packages/v1/source-control-github/src/server/gitHubPullRequestJson.ts @ 82fda87602).
 */
export function normalizePullRequestCheckStatus(value: string): PullRequestCheckStatusKnown {
  switch (value) {
    case "pending":
    case "action-required":
    case "success":
    case "failure":
    case "skipped":
    case "neutral":
    case "cancelled":
      return value;
    default:
      return "neutral";
  }
}

/** What a client can do on a pull request it reads from the host forge: only read it. A fresh object per call. */
export function readOnlyPullRequestCapabilities() {
  return {
    diff: false,
    comment: false,
    actions: [] as never[],
    mergeMethods: [] as never[],
    search: false,
    review: { inlineComment: false, reply: false, resolve: false, verdicts: [] as never[] },
    reviewers: { request: false, listCandidates: false },
  };
}

/** The viewer permissions that go with `readOnlyPullRequestCapabilities`. A fresh object per call. */
export function readOnlyPullRequestViewerPermissions() {
  return {
    actions: [] as never[],
    comment: false,
    resolve: false,
    verdicts: [] as never[],
    requestReviewers: false,
  };
}
