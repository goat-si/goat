// W4-1 History search: the scope tabs (This thread / Subtree / Project / All), the search_threads request each tab
// sends, and the dialog's open state. The host does the work (crates/goat2-host-ws/src/search/ws.rs apply_scope).
import type { ThreadSearchRole, ThreadSearchScope } from "@goat2/contracts-rs";
import { create } from "zustand";

export type HistoryScope = ThreadSearchScope;
export type HistoryRole = "any" | ThreadSearchRole;

/** The message filters under the scope tabs. `since` and `until` are `YYYY-MM-DD` (empty: no bound); the host
 *  reads `until` as the whole of that day. */
export interface HistoryFilters {
  readonly role: HistoryRole;
  readonly since: string;
  readonly until: string;
}

export const NO_HISTORY_FILTERS: HistoryFilters = { role: "any", since: "", until: "" };

export const HISTORY_ROLES: ReadonlyArray<HistoryRole> = ["any", "user", "assistant"];

const DAY = /^\d{4}-\d{2}-\d{2}$/;

/** A filter is set: the search then reads messages only (titles do not match). */
export function historyFiltersActive(filters: HistoryFilters): boolean {
  return filters.role !== "any" || filters.since !== "" || filters.until !== "";
}

export function historyFiltersValid(filters: HistoryFilters): boolean {
  if ((filters.since !== "" && !DAY.test(filters.since)) || (filters.until !== "" && !DAY.test(filters.until))) return false;
  return filters.since === "" || filters.until === "" || filters.since <= filters.until;
}

export const HISTORY_SCOPES: ReadonlyArray<HistoryScope> = ["thread", "subtree", "project", "all"];
export const HISTORY_PAGE_SIZE = 30;
/** A thread or subtree search keeps this many hits of each thread, each with one message on either side. */
export const HISTORY_HITS_PER_THREAD = 5;
export const HISTORY_CONTEXT_MESSAGES = 1;

/** The thread the dialog opened from (null: none open), its project, and the words it opens on (the find bar's query). */
export interface HistoryTarget {
  readonly threadId: string | null;
  readonly projectId: string | null;
  readonly query?: string;
}

export interface HistorySearchInput {
  readonly query: string;
  readonly scope: HistoryScope;
  readonly threadId?: string;
  readonly projectIds?: string[];
  readonly hitsPerThread?: number;
  readonly contextMessages?: number;
  readonly roles?: ThreadSearchRole[];
  readonly since?: string;
  readonly until?: string;
  readonly limit: number;
}

export function availableScopes(target: HistoryTarget): ReadonlySet<HistoryScope> {
  const scopes = new Set<HistoryScope>(["all"]);
  if (target.threadId !== null) {
    scopes.add("thread");
    scopes.add("subtree");
  }
  if (target.projectId !== null) scopes.add("project");
  return scopes;
}

/** The tab the dialog opens on: the narrowest one that can search. */
export function defaultScope(target: HistoryTarget): HistoryScope {
  const available = availableScopes(target);
  return HISTORY_SCOPES.find((scope) => available.has(scope)) ?? "all";
}

/** The request for `query` in `scope`, or null when there is nothing to send (fewer than 2 characters, or a tab
 *  this target cannot search, or dates out of order). */
export function historySearchInput(
  query: string,
  scope: HistoryScope,
  target: HistoryTarget,
  filters: HistoryFilters = NO_HISTORY_FILTERS,
): HistorySearchInput | null {
  const trimmed = query.trim();
  if (Array.from(trimmed).length < 2 || !availableScopes(target).has(scope) || !historyFiltersValid(filters)) return null;
  const base = {
    query: trimmed,
    scope,
    limit: HISTORY_PAGE_SIZE,
    ...(filters.role !== "any" ? { roles: [filters.role] } : {}),
    ...(filters.since !== "" ? { since: filters.since } : {}),
    ...(filters.until !== "" ? { until: filters.until } : {}),
  };
  switch (scope) {
    case "thread":
    case "subtree":
      return {
        ...base,
        threadId: target.threadId ?? "",
        hitsPerThread: HISTORY_HITS_PER_THREAD,
        contextMessages: HISTORY_CONTEXT_MESSAGES,
      };
    case "project":
      return { ...base, projectIds: [target.projectId ?? ""] };
    case "all":
      return base;
  }
}

const useHistorySearchStore = create<{ readonly target: HistoryTarget | null }>(() => ({ target: null }));

export function openHistorySearch(target: HistoryTarget): void {
  useHistorySearchStore.setState({ target });
}

export function closeHistorySearch(): void {
  useHistorySearchStore.setState({ target: null });
}

export function useHistorySearchTarget(): HistoryTarget | null {
  return useHistorySearchStore((state) => state.target);
}
