import { useEffect, useState } from "react";
import type { ProjectCardPager } from "@goat2/client";
import type { ProjectId } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { DEFAULT_REMOTE_SEARCH_DEBOUNCE_MS } from "../palette/search.ts";
import { useThreadSearch } from "../state/queries.ts";

const SEARCH_ENVIRONMENT_IDS = [GOAT2_ENVIRONMENT_ID] as const;

// HostClient.searchThreads hydrates machine-qualified message hits before returning them.
// Title search also works for short queries that don't start a message search. Neither
// path pages the browse cursor. Filter hydrated rows by the sidebar's logical scope,
// which can include remote checkouts with a different project id.
export function usePagedThreadSearch(
  pager: ProjectCardPager | undefined, rawQuery: string, projectIds?: readonly ProjectId[],
) {
  const query = rawQuery.trim();
  const partial = pager !== undefined;
  const messages = useThreadSearch(SEARCH_ENVIRONMENT_IDS, query, !partial && projectIds ? { projectIds } : undefined);
  const [attempt, setAttempt] = useState(0);
  const [result, setResult] = useState<{ query: string; ok: boolean; attempt: number } | null>(null);
  const active = Boolean(partial && query);
  // ratchet-allow react-effect-hooks -- cancel a pending host title read when the debounced query changes
  useEffect(() => {
    if (!pager || !active) return;
    setResult(null);
    let current = true;
    const timer = setTimeout(() => {
      void pager.search(query).then((ok) => {
        if (current) setResult({ query, ok, attempt });
      });
    }, DEFAULT_REMOTE_SEARCH_DEBOUNCE_MS);
    return () => {
      clearTimeout(timer);
      current = false;
      void pager.search("");
    };
  }, [pager, query, active, attempt]);
  const settled = result?.query === query && result.attempt === attempt;
  const failed = active && settled && !result.ok;
  return {
    ...messages,
    isPending: messages.isPending || (active && !settled),
    failed: messages.failed || failed,
    retrySearch: () => {
      if (failed) setAttempt((n) => n + 1);
      if (!failed || messages.failed) messages.retrySearch();
    },
  };
}
