import { useEffect, useState, useSyncExternalStore } from "react";
import type { ProjectCardPager, ProjectPageState } from "@goat2/client";
import { ProjectId } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { DEFAULT_REMOTE_SEARCH_DEBOUNCE_MS } from "../palette/search.ts";
import { useThreadSearch } from "../state/queries.ts";

const noSearch = () => null;
const noSubscribe = () => () => {};
const SEARCH_ENVIRONMENT_IDS = [GOAT2_ENVIRONMENT_ID] as const;

// HostClient.searchThreads hydrates machine-qualified message hits before returning them.
// Title search also works for short queries that don't start a message search. Neither
// path pages the browse cursor. Filter hydrated rows by the sidebar's logical scope,
// which can include remote checkouts with a different project id.
export function usePagedThreadSearch(
  pager: ProjectCardPager | undefined, rawQuery: string,
  projectIds: readonly ProjectId[] | undefined, pages: readonly ProjectPageState[],
  shells: readonly { environmentId: string; projectId: string }[] = [],
  scopedKeys: ReadonlySet<string> | null = null,
  /** Launchers hold back threads (launch_pages/1): those can sit in any project, so the title read is not scoped. */
  titleUnscoped = false,
) {
  const query = rawQuery.trim();
  const partial = pager !== undefined;
  const tail = useSyncExternalStore(pager?.subscribe ?? noSubscribe, pager?.getSearchSnapshot ?? noSearch, noSearch);
  const scopes = titleUnscoped ? undefined : projectIds && pages.flatMap(({ projectId, nodeId }) =>
    projectId === null ? [] : [{ projectId, ...(nodeId ? { nodeId } : {}) }]);
  const scopeKey = scopes && JSON.stringify(scopes);
  // Fully loaded checkouts have no page metadata. Retain their physical
  // ids for message-only hits even when the local project is still paged.
  const ids = projectIds && new Set(projectIds);
  if (ids && query) {
    for (const { projectId } of scopes ?? []) ids.add(ProjectId.make(projectId));
    if (scopedKeys) {
      for (const { environmentId, projectId } of shells) {
        if (scopedKeys.has(environmentId + ":" + projectId)) ids.add(ProjectId.make(projectId));
      }
    }
  }
  const messages = useThreadSearch(SEARCH_ENVIRONMENT_IDS, query, ids ? { projectIds: [...ids] } : undefined);
  const [attempt, setAttempt] = useState(0);
  const [result, setResult] = useState<{ query: string; ok: boolean; attempt: number } | null>(null);
  const active = Boolean(partial && query);
  // ratchet-allow react-effect-hooks -- cancel a pending host title read when the debounced query changes
  useEffect(() => {
    if (!pager || !active) return;
    setResult(null);
    let current = true;
    const timer = setTimeout(() => {
      void pager.search(query, scopeKey ? JSON.parse(scopeKey) : undefined).then((ok) => {
        if (current) setResult({ query, ok, attempt });
      });
    }, DEFAULT_REMOTE_SEARCH_DEBOUNCE_MS);
    return () => {
      clearTimeout(timer);
      current = false;
      void pager.search("");
    };
  }, [pager, query, active, attempt, scopeKey]);
  const settled = result?.query === query && result.attempt === attempt;
  const failed = active && settled && !result.ok;
  return {
    ...messages,
    titleTail: tail && tail.request.query === query && pager ? {
      remaining: tail.remaining, loading: tail.loading, failed: tail.failed, more: () => void pager.moreSearchResults(),
    } : null,
    isPending: messages.isPending || (active && !settled),
    failed: messages.failed || failed,
    retrySearch: () => {
      if (failed) setAttempt((n) => n + 1);
      if (!failed || messages.failed) messages.retrySearch();
    },
  };
}
