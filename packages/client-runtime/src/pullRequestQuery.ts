import type { PullRequestListFilters } from "@goat2/contracts";
import {
  applyPullRequestFilterChange,
  parsePullRequestQuery,
} from "@goat2/client/pull-request-query";

// Moved to @goat2/client (Cut 3D): v1 callers keep this path.
export * from "@goat2/client/pull-request-query";

/**
 * Backward-compatible wrapper for callers whose menu only overlays typed `draft:` qualifiers.
 * No GOAT 2 surface calls it, so it stays in v1 and @goat2/client gains no unwired export.
 */
export function applyPullRequestDraftFilterChange(
  query: string,
  menuFilters: PullRequestListFilters,
  next: PullRequestListFilters,
) {
  const typed = parsePullRequestQuery(query).filters;
  return applyPullRequestFilterChange(query, menuFilters, {
    ...next,
    review: next.review === menuFilters.review ? (typed.review ?? next.review) : next.review,
    checks: next.checks === menuFilters.checks ? (typed.checks ?? next.checks) : next.checks,
  });
}
