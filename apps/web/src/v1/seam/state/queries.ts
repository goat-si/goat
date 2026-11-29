// Seam (lane F): replaces v1 apps/web/src/state/queries.ts @916b5cc. v1 queries.ts holds the environment query atoms. Lifted code imports
// this type (copied verbatim) and, since P3-R 2b, useTurnItemDetail for v1's expanded inspector, read through GOAT 2's get_turn_item.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, OrchestrationV2GetTurnItemResult, ProjectEntry, ThreadId, TurnItemId } from "@goat/contracts";
import { useEnvironmentQuery } from "../../state/query";
import { turnItemDetailFamily, turnItemDetailKey } from "../goat2/timeline/hostItems";
import type { AsyncResult, Atom } from "effect/reactivity";

/** Reads one item's detail from somewhere other than the environment, as the guest page does. */
export type TurnItemDetailSource = (input: {
  readonly threadId: ThreadId;
  readonly itemId: TurnItemId;
  readonly revision: string;
}) => Atom.Atom<AsyncResult.AsyncResult<OrchestrationV2GetTurnItemResult, unknown>>;

/** v1 useTurnItemDetail (state/queries.ts:487-507): a source (guest pages) wins; otherwise GOAT 2's get_turn_item (P3-R 2b). */
export function useTurnItemDetail(
  target: {
    readonly environmentId: EnvironmentId;
    readonly threadId: ThreadId;
    readonly itemId: TurnItemId;
    readonly revision: string;
  } | null,
  source?: TurnItemDetailSource,
) {
  return useEnvironmentQuery<OrchestrationV2GetTurnItemResult, unknown>(
    target === null
      ? null
      : source
        ? source({ threadId: target.threadId, itemId: target.itemId, revision: target.revision })
        : turnItemDetailFamily(turnItemDetailKey(target.threadId, target.itemId, target.revision)),
  );
}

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
