// Seam (lane F): replaces v1 apps/web/src/state/queries.ts @916b5cc. v1 queries.ts holds the environment query atoms. Lifted code imports only this type, copied verbatim.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, OrchestrationV2GetTurnItemResult, ProjectEntry, ThreadId, TurnItemId } from "@goat/contracts";
import type { AsyncResult, Atom } from "effect/reactivity";
import type { VcsListRefsResult, VcsRef } from "@goat/contracts";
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

// Lane P3-F: the Files tab's path search. v1 asks the environment's search index (state/queries.ts:302-354); GOAT 2's
// search index (`apps/engine-helper`, PRD part3/files.md decision 2) is the next P3-F slice. Until then this returns
// no matches, so the lifted FileBrowserPanel searches the folders it has listed, as v1 does for a host folder
// (FileBrowserPanel.tsx `hostFolder`: "search only loaded folders"). While a query is typed it reports that scope as
// its error, which also keeps the panel from saying "No matching files" about folders it never opened.
const SEARCH_SCOPE_NOTE = "Search covers the folders opened so far; searching the whole workspace is planned.";
const NO_PROJECT_ENTRIES: readonly ProjectEntry[] = [];
const noRefresh = () => {};
export function useProjectPathSearch(
  target: { readonly environmentId: EnvironmentId | null; readonly cwd: string | null; readonly query: string | null },
  _limit: number,
  _options?: { readonly allowEmptyQuery?: boolean },
) {
  return {
    entries: NO_PROJECT_ENTRIES,
    error: (target.query?.trim() ? SEARCH_SCOPE_NOTE : null) as string | null,
    isPending: false,
    searchedTarget: target,
    searchedQuery: target.query?.trim() ?? "",
    truncated: false,
    refresh: noRefresh,
  };
}
// P3-D (lifted diffs/DiffPanelTurn.tsx): an edit's own patch is read with v1 getTurnItem once the timeline's tool rows
// open the Changes tab (P3-R); until then nothing asks for one and the read stays empty (v1 useEnvironmentQuery(null)).
export function useTurnItemDetail(
  _target: unknown,
  _source?: TurnItemDetailSource,
): { readonly data: OrchestrationV2GetTurnItemResult | null; readonly error: string | null; readonly isPending: boolean } {
  return NO_TURN_ITEM_DETAIL;
}
const NO_TURN_ITEM_DETAIL = { data: null, error: null, isPending: false } as const;
