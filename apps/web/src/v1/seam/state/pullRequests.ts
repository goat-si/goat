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

// P3-W (lifted RightPanelTab.tsx, a pull request tab's state icon): v1 state/pullRequests.ts:57-73 verbatim.
function compareSummaries(current: PullRequestSummary, incoming: PullRequestSummary): number {
  const merged = Number(incoming.state === "merged") - Number(current.state === "merged");
  if (merged !== 0) return merged;
  const updated = Date.parse(incoming.updatedAt) - Date.parse(current.updatedAt);
  if (updated !== 0) return updated;
  if (current.observedAt === undefined && incoming.observedAt === undefined) return 0;
  return (incoming.observedAt ?? -Infinity) - (current.observedAt ?? -Infinity);
}

export function newestPullRequestSummary(
  current: PullRequestSummary | null,
  observed: PullRequestSummary | null,
): PullRequestSummary | null {
  if (current === null) return observed;
  if (observed === null) return current;
  return compareSummaries(current, observed) >= 0 ? observed : current;
}

// P3-W: v1's pull request query atoms (pullRequests.ts:408). GOAT 2 has no pull request queries until P3-G, so a pull
// request tab asks for no detail (the tab reads it only when the environment reports the pullRequests capability,
// which GOAT 2's server config never does: seam state/entities.ts useServerConfigs reports no capabilities).
export const pullRequestEnvironment = {
  detail(_input: { readonly environmentId: EnvironmentId; readonly input: unknown }): Atom.Atom<AsyncResult.AsyncResult<PullRequestDetail, never>> | null {
    return null;
  },
};
