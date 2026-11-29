// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/state/pullRequests.ts @916b5cc. GOAT 2 has no pull request queries yet (PR summaries are Part 3), so there is no detail atom (v1's "no query") and no shared summary.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { AsyncResult, Atom } from "effect/reactivity";
import type { EnvironmentId, PullRequestDetail, PullRequestSummary } from "@goat/contracts";

export function linkedPullRequestDetailAtom(_input: {
  readonly environmentId: EnvironmentId;
  readonly input: unknown;
}): Atom.Atom<AsyncResult.AsyncResult<PullRequestDetail, never>> | null {
  return null;
}

export function useSharedPullRequestSummary(_environmentId: EnvironmentId | null, _reference: unknown): PullRequestSummary | null {
  return null;
}
