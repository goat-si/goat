// Seam (lane F): replaces v1 apps/web/src/state/queries.ts @916b5cc. v1 queries.ts holds the environment query atoms. Lifted code imports only this type, copied verbatim.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { OrchestrationV2GetTurnItemResult, ThreadId, TurnItemId } from "@goat/contracts";
import type { AsyncResult, Atom } from "effect/reactivity";
import type { EnvironmentId, VcsListRefsResult, VcsRef } from "@goat/contracts";
import { GOAT2_REFS_UNAVAILABLE } from "./vcs";

// Lane F (new-thread brief, BranchToolbar): v1 usePaginatedBranches (queries.ts:202-282) with no ref pages: GOAT 2's host
// lists no refs yet, so the selector gets v1's empty result and the host's reason as its error (when it has a folder).
const NO_REFS: ReadonlyArray<VcsRef> = [];
export function usePaginatedBranches(target: { readonly environmentId: EnvironmentId | null; readonly cwd: string | null; readonly query?: string }) {
  return {
    data: null as VcsListRefsResult | null,
    refs: NO_REFS,
    error: target.environmentId !== null && target.cwd !== null ? GOAT2_REFS_UNAVAILABLE : null,
    isPending: false,
    isFetchingNextPage: false,
    refresh: () => {},
    loadNext: () => {},
  };
}

/** Reads one item's detail from somewhere other than the environment, as the guest page does. */
export type TurnItemDetailSource = (input: {
  readonly threadId: ThreadId;
  readonly itemId: TurnItemId;
  readonly revision: string;
}) => Atom.Atom<AsyncResult.AsyncResult<OrchestrationV2GetTurnItemResult, unknown>>;
