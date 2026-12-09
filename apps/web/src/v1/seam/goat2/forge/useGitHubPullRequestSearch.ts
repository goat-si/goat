// GitHub-wide pull request search for the full-screen list (lane L5, docs/design/forge-cross-repo-search.md).
import { useState, type Dispatch, type RefObject, type SetStateAction } from "react";
import type { CommandBody } from "../../../../host/wire.ts";
import type { PullRequestInvolvement, PullRequestListState, PullRequestSearchCursor } from "@goat2/contracts-rs";
import { webT } from "../../../../i18n/index.ts";
import type { ForgePort } from "./forgePort.ts";
import {
  buildListedPullRequests, classifyListError, mergeListedPullRequests,
  type ListedPullRequest, type ProjectPullRequestError,
} from "./pullRequestsScreen.logic.ts";
import { parsePullRequestSearchText, searchRelationForInvolvement, type PullRequestListScope } from "./pullRequestSearch.logic.ts";

type SearchProject = { readonly id: string; readonly title: string; readonly workspaceRoot: string };

/** The open search: where its rows open from and how to continue it. */
export interface SearchPageState {
  readonly project: SearchProject;
  readonly request: Omit<CommandBody<"pull_request_search">, "type" | "cursor">;
  readonly nextCursor?: PullRequestSearchCursor | undefined;
  readonly truncated: boolean;
  readonly unresolved: ReadonlyArray<string>;
}

/** Search rows open with the anchor project's cwd but are labelled with their own repository. */
function searchEntries(project: SearchProject, items: Parameters<typeof buildListedPullRequests>[1]): ReadonlyArray<ListedPullRequest> {
  return buildListedPullRequests(project, items).map((entry) => ({ ...entry, projectTitle: entry.summary.repository }));
}

function searchError(project: SearchProject, error: unknown): ProjectPullRequestError {
  return { projectId: project.id, projectTitle: webT("pulls.scope.github"), cwd: project.workspaceRoot, ...classifyListError(error) };
}

export interface SearchListSetters {
  readonly setEntries: Dispatch<SetStateAction<ReadonlyArray<ListedPullRequest>>>;
  readonly setErrors: Dispatch<SetStateAction<ReadonlyArray<ProjectPullRequestError>>>;
  readonly setLoading: (loading: boolean) => void;
  readonly setLoadingMore: (loading: boolean) => void;
  readonly setHasLoadedOnce: (loaded: boolean) => void;
}

// Outside the hook: React Compiler does not compile try/finally.
async function loadMoreSearchResults(
  search: ForgePort["searchPullRequests"],
  page: SearchPageState | null,
  loadingMore: boolean,
  list: SearchListSetters,
  requestSeqRef: RefObject<number>,
  setSearchPage: Dispatch<SetStateAction<SearchPageState | null>>,
) {
  if (!search || !page?.nextCursor || loadingMore) return;
  list.setLoadingMore(true);
  const seq = requestSeqRef.current;
  try {
    const result = await search({ ...page.request, cursor: page.nextCursor });
    if (requestSeqRef.current !== seq) return;
    list.setEntries((prev) => mergeListedPullRequests([prev, searchEntries(page.project, result.items)]));
    setSearchPage({ ...page, nextCursor: result.nextCursor, truncated: result.truncated });
    list.setErrors([]);
  } catch (error) {
    if (requestSeqRef.current === seq) list.setErrors([searchError(page.project, error)]);
  } finally {
    if (requestSeqRef.current === seq) list.setLoadingMore(false);
  }
}

/** Scope state plus the first page and load-more reads; the screen owns the list it fills. */
export function useGitHubPullRequestSearch(port: ForgePort, list: SearchListSetters, requestSeqRef: RefObject<number>) {
  const [listScope, setListScope] = useState<PullRequestListScope>("workspace");
  const [searchPage, setSearchPage] = useState<SearchPageState | null>(null);
  const search = port.searchPullRequests;
  const active = listScope === "github" && search !== undefined;

  /** Starts the first page when GitHub scope is active; returns its cancel, or null for the workspace lists. */
  const start = (seq: number, project: SearchProject | undefined, text: string, involvement: PullRequestInvolvement,
    state: PullRequestListState, limit: number): (() => void) | null => {
    setSearchPage(null);
    if (!active || !search || !project) return null;
    const parsed = parsePullRequestSearchText(text);
    const request: SearchPageState["request"] = {
      cwd: project.workspaceRoot, state, limit,
      relation: searchRelationForInvolvement(involvement, parsed.repositories !== undefined || parsed.organizations !== undefined),
      ...(parsed.query ? { query: parsed.query } : {}),
      ...(parsed.repositories ? { repositories: [...parsed.repositories] } : {}),
      ...(parsed.organizations ? { organizations: [...parsed.organizations] } : {}),
    };
    let cancelled = false;
    const stale = () => cancelled || requestSeqRef.current !== seq;
    list.setLoading(true);
    void search(request).then(
      (result) => {
        if (stale()) return;
        list.setEntries(searchEntries(project, result.items));
        list.setErrors([]);
        setSearchPage({ project, request, nextCursor: result.nextCursor, truncated: result.truncated, unresolved: result.unresolved ?? [] });
      },
      (error: unknown) => {
        if (stale()) return;
        list.setEntries([]);
        list.setErrors([searchError(project, error)]);
      },
    ).finally(() => {
      if (stale()) return;
      list.setLoading(false);
      list.setHasLoadedOnce(true);
    });
    return () => { cancelled = true; };
  };

  const loadMore = (loadingMore: boolean) => loadMoreSearchResults(search, searchPage, loadingMore, list, requestSeqRef, setSearchPage);

  return {
    /** Undefined when the host cannot search, so the toolbar hides the switch. */
    scope: search ? listScope : undefined,
    setScope: setListScope,
    active,
    canLoadMore: searchPage?.nextCursor !== undefined,
    truncated: searchPage?.truncated === true,
    unresolved: active ? (searchPage?.unresolved ?? []) : [],
    start,
    loadMore,
  };
}
