// Full-screen Pull Requests inbox and split detail reader for GOAT 2's `/pull-requests` route (`mode: "pulls"`).
import { useEffect, useRef, useState, type RefObject } from "react";
import type { Project, PullRequestCheck, PullRequestDetail, PullRequestDetailTab, PullRequestSearchCursor } from "@goat2/contracts-rs";
import {
  LayersIcon,
  MaximizeIcon,
  MinimizeIcon,
  PlusIcon,
  XIcon,
} from "../../../components/solar";
import { isCommandPaletteOpen, openCommandPalette } from "../../../commandPaletteBus";
import { PullRequestGlyph } from "../../../components/pullRequest/pullRequestIcons";
import { WorkspacePageContainer } from "../../../components/WorkspacePageContainer";
import { Badge } from "../../../components/ui/badge";
import { Button } from "../../../components/ui/button";
import {
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "../../../components/ui/empty";
import { RefreshIcon } from "../../../components/ui/refresh-icon";
import { ScrollArea } from "../../../components/ui/scroll-area";
import { Separator } from "../../../components/ui/separator";
import { Spinner } from "../../../components/ui/spinner";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { cn } from "../../../lib/utils";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { useWebT } from "../../../../i18n/index.ts";
import { summaryToRef, useForgePort } from "./forgePort.ts";
import type { CommandBody } from "../../../../host/wire.ts";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface.tsx";
import { PullRequestListSkeleton, V1PullRequestsRow } from "./V1PullRequestsRow.tsx";
import { V1PullRequestsToolbar } from "./V1PullRequestsToolbar.tsx";
import {
  parsePullRequestSearchText,
  searchRelationForInvolvement,
  type PullRequestListScope,
} from "./pullRequestSearch.logic.ts";
import {
  buildListedPullRequests,
  classifyListError,
  dedupeWorkspaceProjects,
  DEFAULT_PULL_REQUEST_FILTERS,
  extractPullRequestAuthors,
  extractPullRequestExcerpt,
  extractPullRequestHosts,
  filterPullRequests,
  groupPullRequests,
  hasAnyNonDefaultFilter,
  isNoRepositoryError,
  mergeExternalPullRequestFilters,
  mergeListedPullRequests,
  partitionPullRequestsByInvolvement,
  PULL_REQUEST_LIST_PAGE_LIMIT,
  readPullRequestScreenFilters,
  sortPullRequests,
  writePullRequestScreenFilters,
  type ListedPullRequest,
  type ProjectPullRequestError,
  type ProjectPullRequestPageState,
  type PullRequestExternalFilterPatch,
  type PullRequestInvolvementGroupKey,
  type PullRequestInvolvementKeys,
  type PullRequestLabel,
  type PullRequestRowEnrichment,
  type PullRequestScreenFilters,
} from "./pullRequestsScreen.logic.ts";

const WIDE_SPLIT_MEDIA_QUERY = "(min-width: 1024px)";
const INITIAL_EXCERPT_PREFETCH_COUNT = 5;
const INTENT_PREFETCH_DELAY_MS = 120;

function isWideSplitViewport(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia(WIDE_SPLIT_MEDIA_QUERY).matches
  );
}

function isEditableKeyboardTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  const tag = target.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT";
}

function scrollPullRequestRowIntoView(key: string): void {
  if (typeof document === "undefined") return;
  const rows = document.querySelectorAll<HTMLElement>("[data-pulls-row]");
  for (const row of rows) {
    if (row.getAttribute("data-pulls-row") === key) {
      row.scrollIntoView?.({ block: "nearest" });
      return;
    }
  }
}

const INVOLVEMENT_GROUP_LABEL_KEYS = {
  authored: "pulls.group.authored",
  reviewRequested: "pulls.group.reviewRequested",
  others: "pulls.group.others",
} as const satisfies Record<PullRequestInvolvementGroupKey, string>;

type PartitionPage = ProjectPullRequestPageState & { involvement: "authored" | "reviewing" };

/** The open GitHub-wide search (lane L5): where its rows open from and how to continue it. */
interface SearchPageState {
  readonly project: { readonly id: string; readonly title: string; readonly workspaceRoot: string };
  readonly request: Omit<CommandBody<"pull_request_search">, "type" | "cursor">;
  readonly nextCursor?: PullRequestSearchCursor | undefined;
  readonly unresolved: ReadonlyArray<string>;
}

export interface V1PullRequestsScreenProps {
  readonly projects: ReadonlyArray<Pick<Project, "id" | "title" | "workspaceRoot" | "archivedAt" | "deletedAt">>;
  readonly projectsUnavailable: string | null;
  readonly externalFilters?: PullRequestExternalFilterPatch | undefined;
  readonly externalFiltersVersion?: number | undefined;
  readonly externalSubmitVersion?: number | undefined;
  readonly onFiltersChange?: ((filters: PullRequestScreenFilters) => void) | undefined;
  readonly hideToolbarSearch?: boolean | undefined;
  readonly externalSearchInputRef?: RefObject<HTMLInputElement | null> | undefined;
}

export function V1PullRequestsScreen({
  projects, projectsUnavailable, externalFilters, externalFiltersVersion, externalSubmitVersion,
  onFiltersChange, hideToolbarSearch = false, externalSearchInputRef,
}: V1PullRequestsScreenProps) {
  const webT = useWebT();
  const client = useOptionalHostClient();
  const { port, enabled, version } = useForgePort(client);
  const workspaceProjects = dedupeWorkspaceProjects(projects);
  const projectScopeKey = workspaceProjects.map((p) => `${p.id}\0${p.workspaceRoot}`).join("|");

  const [filters, setFilters] = useState<PullRequestScreenFilters>(readPullRequestScreenFilters);
  const [submittedQuery, setSubmittedQuery] = useState(() => filters.query.trim());
  const [seenExternalVersion, setSeenExternalVersion] = useState(externalFiltersVersion ?? 0);
  let effectiveFilters = filters;
  if (externalFiltersVersion !== undefined && externalFilters && externalFiltersVersion !== seenExternalVersion) {
    setSeenExternalVersion(externalFiltersVersion);
    effectiveFilters = mergeExternalPullRequestFilters(filters, externalFilters);
    setFilters(effectiveFilters);
    if (externalFilters.query !== undefined && externalFilters.query.trim().length === 0) setSubmittedQuery("");
  }
  const [seenSubmitVersion, setSeenSubmitVersion] = useState(externalSubmitVersion ?? 0);
  if (externalSubmitVersion !== undefined && externalSubmitVersion !== seenSubmitVersion) {
    setSeenSubmitVersion(externalSubmitVersion);
    setSubmittedQuery(effectiveFilters.query.trim());
  }
  const persistedExternalVersionRef = useRef(externalFiltersVersion ?? 0);
  // ratchet-allow react-effect-hooks -- persists externally synced sidebar filter changes to localStorage outside render
  useEffect(() => {
    if (seenExternalVersion === persistedExternalVersionRef.current) return;
    persistedExternalVersionRef.current = seenExternalVersion;
    writePullRequestScreenFilters(filters);
  }, [filters, seenExternalVersion]);
  // A saved project filter whose project was removed or archived scopes to every project instead of
  // leaving the list empty on each visit; the saved value stays until the person changes it.
  const scopedProjectId = workspaceProjects.some((project) => project.id === filters.projectId)
    ? filters.projectId
    : "";
  const scopedFilters: PullRequestScreenFilters =
    scopedProjectId === filters.projectId ? filters : { ...filters, projectId: scopedProjectId };
  const [entries, setEntries] = useState<ReadonlyArray<ListedPullRequest>>([]);
  const [involvementKeys, setInvolvementKeys] = useState<PullRequestInvolvementKeys | null>(null);
  const [pages, setPages] = useState<ReadonlyArray<ProjectPullRequestPageState>>([]);
  const [partitionPages, setPartitionPages] = useState<ReadonlyArray<PartitionPage>>([]);
  const [errors, setErrors] = useState<ReadonlyArray<ProjectPullRequestError>>([]);
  const [loading, setLoading] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [hasLoadedOnce, setHasLoadedOnce] = useState(false);
  const [refreshTick, setRefreshTick] = useState(0);
  const [listScope, setListScope] = useState<PullRequestListScope>("workspace");
  const [searchPage, setSearchPage] = useState<SearchPageState | null>(null);

  const [selectedEntry, setSelectedEntry] = useState<ListedPullRequest | null>(null);
  const [detailTab, setDetailTab] = useState<PullRequestDetailTab>("summary");
  const [detailMaximized, setDetailMaximized] = useState(false);
  const [enrichmentByKey, setEnrichmentByKey] = useState<Record<string, PullRequestRowEnrichment>>({});

  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const externalSearchRefHolder = useRef(externalSearchInputRef);
  externalSearchRefHolder.current = externalSearchInputRef;
  const requestSeqRef = useRef(0);
  const userDismissedDetailRef = useRef(false);
  const selectedEntryRef = useRef<ListedPullRequest | null>(null);
  const detailMaximizedRef = useRef(false);
  const orderedEntriesRef = useRef<ReadonlyArray<ListedPullRequest>>([]);
  const prefetchedDetailKeysRef = useRef(new Set<string>());
  const prefetchedLabelKeysRef = useRef(new Set<string>());
  const intentTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  selectedEntryRef.current = selectedEntry;
  detailMaximizedRef.current = detailMaximized;

  const hydrateEntryEnrichment = (
    key: string,
    patch: {
      readonly bodyExcerpt?: string | undefined;
      readonly labels?: ReadonlyArray<PullRequestLabel> | undefined;
    },
  ) => {
    if (!patch.bodyExcerpt && !patch.labels) return;
    setEnrichmentByKey((prev) => {
      const existing = prev[key];
      const nextExcerpt = patch.bodyExcerpt ?? existing?.bodyExcerpt;
      const nextLabels = patch.labels ?? existing?.labels;
      if (existing?.bodyExcerpt === nextExcerpt && existing?.labels === nextLabels) return prev;
      return {
        ...prev,
        [key]: {
          ...(nextExcerpt ? { bodyExcerpt: nextExcerpt } : {}),
          ...(nextLabels ? { labels: nextLabels } : {}),
        },
      };
    });
  };

  const hydrateFromDetail = (key: string, detail: PullRequestDetail) => {
    const excerpt = extractPullRequestExcerpt(detail.body);
    if (excerpt) hydrateEntryEnrichment(key, { bodyExcerpt: excerpt });
  };

  const prefetchEntryEnrichment = (entry: ListedPullRequest) => {
    if (!enabled) return;
    const seqAtStart = requestSeqRef.current;
    const ref = summaryToRef(entry.summary);
    if (!entry.bodyExcerpt && !prefetchedDetailKeysRef.current.has(entry.key)) {
      prefetchedDetailKeysRef.current.add(entry.key);
      void port
        .getPullRequest({
          cwd: entry.cwd,
          pullRequest: ref,
          includeDetail: true,
        })
        .then((loaded) => {
          if (requestSeqRef.current !== seqAtStart) return;
          if (loaded.detail) hydrateFromDetail(entry.key, loaded.detail);
        })
        .catch(() => {
          if (requestSeqRef.current === seqAtStart) {
            prefetchedDetailKeysRef.current.delete(entry.key);
          }
        });
    }
    if ((!entry.labels || entry.labels.length === 0) && !prefetchedLabelKeysRef.current.has(entry.key)) {
      if (port.listPullRequestLabels) {
        if (port.supportsPullRequestLabels && !port.supportsPullRequestLabels()) return;
        prefetchedLabelKeysRef.current.add(entry.key);
        void port
          .listPullRequestLabels({ cwd: entry.cwd, pullRequest: ref })
          .then((applied) => {
            if (requestSeqRef.current !== seqAtStart) return;
            if (applied.length > 0) hydrateEntryEnrichment(entry.key, { labels: applied });
          })
          .catch(() => {
            if (requestSeqRef.current === seqAtStart) {
              prefetchedLabelKeysRef.current.delete(entry.key);
            }
          });
      } else if (port.getPrLabelCandidates) {
        prefetchedLabelKeysRef.current.add(entry.key);
        void port
          .getPrLabelCandidates({ cwd: entry.cwd, pullRequest: ref, input: {} })
          .then((list) => {
            if (requestSeqRef.current !== seqAtStart) return;
            const applied = list.candidates
              .filter((candidate) => candidate.isApplied)
              .map((candidate) => ({ name: candidate.name, color: candidate.color }));
            if (applied.length > 0) hydrateEntryEnrichment(entry.key, { labels: applied });
          })
          .catch(() => {
            if (requestSeqRef.current === seqAtStart) {
              prefetchedLabelKeysRef.current.delete(entry.key);
            }
          });
      }
    }
  };

  const handleRowIntent = (entry: ListedPullRequest | null) => {
    if (intentTimerRef.current !== null) {
      clearTimeout(intentTimerRef.current);
      intentTimerRef.current = null;
    }
    if (!entry) return;
    intentTimerRef.current = setTimeout(() => {
      intentTimerRef.current = null;
      prefetchEntryEnrichment(entry);
    }, INTENT_PREFETCH_DELAY_MS);
  };

  const handleSelectEntry = (entry: ListedPullRequest) => {
    userDismissedDetailRef.current = false;
    setSelectedEntry(entry);
    prefetchEntryEnrichment(entry);
  };

  const handleRowIntentRef = useRef(handleRowIntent);
  handleRowIntentRef.current = handleRowIntent;

  // ratchet-allow react-effect-hooks -- debounces search query changes before querying host pull_request_list
  useEffect(() => {
    const trimmed = filters.query.trim();
    if (trimmed === submittedQuery) return;
    const timer = setTimeout(() => setSubmittedQuery(trimmed), 220);
    return () => clearTimeout(timer);
  }, [filters.query, submittedQuery]);

  // ratchet-allow react-effect-hooks -- binds Cmd/Ctrl+F search focus, J/K/Arrow row triage, and Escape to close detail pane
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing) return;
      if (
        (event.metaKey || event.ctrlKey) &&
        !event.altKey &&
        !event.shiftKey &&
        event.key.toLowerCase() === "f" &&
        !detailMaximizedRef.current
      ) {
        event.preventDefault();
        const searchTarget = externalSearchRefHolder.current?.current ?? searchInputRef.current;
        searchTarget?.focus();
        searchTarget?.select();
        return;
      }
      if (
        isCommandPaletteOpen() ||
        document.querySelector('[role="dialog"], [data-command-palette-open="true"], [data-popup][data-open]')
      ) {
        return;
      }
      if (event.key === "Escape" && !event.repeat && selectedEntryRef.current !== null) {
        event.preventDefault();
        event.stopPropagation();
        userDismissedDetailRef.current = true;
        setSelectedEntry(null);
        setDetailMaximized(false);
        return;
      }
      if (
        !event.metaKey &&
        !event.ctrlKey &&
        !event.altKey &&
        !isEditableKeyboardTarget(event.target)
      ) {
        const key = event.key;
        const delta =
          key === "ArrowDown" || (!event.shiftKey && key.toLowerCase() === "j")
            ? 1
            : key === "ArrowUp" || (!event.shiftKey && key.toLowerCase() === "k")
              ? -1
              : 0;
        if (delta !== 0) {
          const ordered = orderedEntriesRef.current;
          if (ordered.length === 0) return;
          event.preventDefault();
          const currentSelected = selectedEntryRef.current;
          const currentIndex = currentSelected
            ? ordered.findIndex((item) => item.key === currentSelected.key)
            : -1;
          const nextIndex =
            currentIndex === -1
              ? delta > 0
                ? 0
                : ordered.length - 1
              : Math.max(0, Math.min(ordered.length - 1, currentIndex + delta));
          const next = ordered[nextIndex];
          if (next) {
            userDismissedDetailRef.current = false;
            selectedEntryRef.current = next;
            setSelectedEntry(next);
            handleRowIntentRef.current(next);
            scrollPullRequestRowIntoView(next.key);
          }
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      if (intentTimerRef.current !== null) {
        clearTimeout(intentTimerRef.current);
        intentTimerRef.current = null;
      }
    };
  }, []);

  // ratchet-allow react-effect-hooks -- queries host pull_request_list across registered workspace projects when scope or filters change
  useEffect(() => {
    const seq = ++requestSeqRef.current;
    prefetchedDetailKeysRef.current.clear();
    prefetchedLabelKeysRef.current.clear();
    setEnrichmentByKey({});
    setLoadingMore(false);
    setInvolvementKeys(null);
    setPartitionPages([]);
    if (!enabled || projectsUnavailable !== null || workspaceProjects.length === 0) {
      setEntries([]);
      setPages([]);
      setErrors([]);
      setLoading(false);
      setHasLoadedOnce(true);
      return;
    }
    const listPullRequests = port.listPullRequests;
    if (!listPullRequests) {
      setEntries([]);
      setPages([]);
      setErrors([
        {
          projectId: "",
          projectTitle: webT("nav.pullRequests"),
          cwd: "",
          code: "not_available",
          reason: "not_available",
          message: webT("pulls.listUnsupported"),
        },
      ]);
      setLoading(false);
      setHasLoadedOnce(true);
      return;
    }

    const targets = scopedProjectId
      ? workspaceProjects.filter((project) => project.id === scopedProjectId)
      : workspaceProjects;
    if (targets.length === 0) {
      setEntries([]);
      setPages([]);
      setErrors([]);
      setLoading(false);
      setHasLoadedOnce(true);
      return;
    }

    setSearchPage(null);
    const searchPullRequests = port.searchPullRequests;
    if (listScope === "github" && searchPullRequests) {
      // One search across every repository the host's account can see; rows open with this project's cwd.
      const anchor = targets[0]!;
      const parsed = parsePullRequestSearchText(submittedQuery);
      const request: SearchPageState["request"] = {
        cwd: anchor.workspaceRoot,
        relation: searchRelationForInvolvement(filters.involvement, parsed.repositories !== undefined || parsed.organizations !== undefined),
        state: filters.state,
        limit: PULL_REQUEST_LIST_PAGE_LIMIT,
        ...(parsed.query ? { query: parsed.query } : {}),
        ...(parsed.repositories ? { repositories: [...parsed.repositories] } : {}),
        ...(parsed.organizations ? { organizations: [...parsed.organizations] } : {}),
      };
      let searchCancelled = false;
      setLoading(true);
      setPages([]);
      void searchPullRequests(request).then(
        (result) => {
          if (searchCancelled || requestSeqRef.current !== seq) return;
          setEntries(buildListedPullRequests(anchor, result.items));
          setErrors([]);
          setSearchPage({ project: anchor, request, nextCursor: result.nextCursor, unresolved: result.unresolved ?? [] });
        },
        (error: unknown) => {
          if (searchCancelled || requestSeqRef.current !== seq) return;
          setEntries([]);
          setErrors([{ projectId: anchor.id, projectTitle: webT("pulls.scope.github"), cwd: anchor.workspaceRoot, ...classifyListError(error) }]);
        },
      ).finally(() => {
        if (searchCancelled || requestSeqRef.current !== seq) return;
        setLoading(false);
        setHasLoadedOnce(true);
      });
      return () => {
        searchCancelled = true;
      };
    }

    let cancelled = false;
    setLoading(true);
    // v1 PullRequestsPage.tsx:344-368: the All view without a typed query also asks for the viewer's
    // authored and review-requested PRs so it can group them first.
    const wantInvolvementGroups = filters.involvement === "all" && submittedQuery.length === 0;
    void Promise.allSettled(
      targets.map(async (project) => {
        const base = {
          cwd: project.workspaceRoot,
          state: filters.state,
          limit: PULL_REQUEST_LIST_PAGE_LIMIT,
          ...(submittedQuery ? { query: submittedQuery } : {}),
        };
        const result = await listPullRequests({ ...base, involvement: filters.involvement });
        const partitions = wantInvolvementGroups
          ? Promise.allSettled([
              listPullRequests({ ...base, host: result.host, repository: result.repository, involvement: "authored" }),
              listPullRequests({ ...base, host: result.host, repository: result.repository, involvement: "reviewing" }),
            ])
          : null;
        return { project, result, partitions: partitions ? await partitions : null };
      }),
    ).then((settled) => {
      if (cancelled || requestSeqRef.current !== seq) return;
      const batches: ReadonlyArray<ListedPullRequest>[] = [];
      const nextPages: ProjectPullRequestPageState[] = [];
      const nextPartitionPages: PartitionPage[] = [];
      const nextErrors: ProjectPullRequestError[] = [];
      let repoProjectCount = 0;
      // Involvement groups show only when every listed project answered both partition lists;
      // otherwise the list keeps its repository grouping (it never claims "nothing authored").
      let involvementComplete = wantInvolvementGroups;
      const authoredKeys = new Set<string>();
      const reviewingKeys = new Set<string>();

      for (let i = 0; i < settled.length; i += 1) {
        const outcome = settled[i];
        const project = targets[i];
        if (!outcome || !project) continue;
        if (outcome.status === "fulfilled") {
          repoProjectCount += 1;
          const { result, partitions } = outcome.value;
          batches.push(buildListedPullRequests(project, result.items));
          const [authored, reviewing] = partitions ?? [];
          if (authored?.status === "fulfilled" && reviewing?.status === "fulfilled") {
            const authoredEntries = buildListedPullRequests(project, authored.value.items);
            const reviewingEntries = buildListedPullRequests(project, reviewing.value.items);
            batches.push(authoredEntries, reviewingEntries);
            for (const entry of authoredEntries) authoredKeys.add(entry.key);
            for (const entry of reviewingEntries) reviewingKeys.add(entry.key);
            for (const [involvement, partition] of [["authored", authored.value], ["reviewing", reviewing.value]] as const) {
              nextPartitionPages.push({
                projectId: project.id, projectTitle: project.title, cwd: project.workspaceRoot,
                host: result.host, repository: result.repository, involvement,
                continues: partition.continues, truncated: partition.truncated, nextCursor: partition.nextCursor,
              });
            }
          } else {
            involvementComplete = false;
          }
          nextPages.push({
            projectId: project.id,
            projectTitle: project.title,
            cwd: project.workspaceRoot,
            host: result.host,
            repository: result.repository,
            continues: result.continues,
            truncated: result.truncated,
            nextCursor: result.nextCursor,
          });
        } else {
          const info = classifyListError(outcome.reason);
          nextErrors.push({
            projectId: project.id,
            projectTitle: project.title,
            cwd: project.workspaceRoot,
            ...info,
          });
        }
      }

      const surfacedErrors =
        repoProjectCount > 0
          ? nextErrors.filter((error) => !isNoRepositoryError(error))
          : nextErrors;

      const mergedEntries = mergeListedPullRequests(batches);
      const nextInvolvementKeys =
        involvementComplete && repoProjectCount > 0
          ? { authored: authoredKeys, reviewing: reviewingKeys }
          : null;
      setEntries(mergedEntries);
      setInvolvementKeys(nextInvolvementKeys);
      setPages(nextPages);
      setPartitionPages(involvementComplete ? nextPartitionPages : []);
      setErrors(surfacedErrors);
      setLoading(false);
      setHasLoadedOnce(true);

      const initialVisible = sortPullRequests(
        filterPullRequests(mergedEntries, scopedFilters),
        filters.sort,
      );
      const initialGroups =
        nextInvolvementKeys !== null && filters.involvement === "all"
          ? partitionPullRequestsByInvolvement(initialVisible, nextInvolvementKeys)
          : groupPullRequests(initialVisible);
      const initialOrdered = initialGroups.flatMap((group) => group.entries);
      if (
        isWideSplitViewport() &&
        !userDismissedDetailRef.current &&
        selectedEntryRef.current === null &&
        initialOrdered[0]
      ) {
        setSelectedEntry(initialOrdered[0]);
      }
      for (const candidate of initialOrdered.slice(0, INITIAL_EXCERPT_PREFETCH_COUNT)) {
        if (!candidate.bodyExcerpt || !candidate.labels || candidate.labels.length === 0) {
          prefetchEntryEnrichment(candidate);
        }
      }
    });

    return () => {
      cancelled = true;
    };
  }, [
    enabled,
    projectsUnavailable,
    projectScopeKey,
    scopedProjectId,
    filters.state,
    filters.involvement,
    submittedQuery,
    refreshTick,
    version,
    port,
    listScope,
  ]);

  const continuablePages = [...pages.map((page) => ({ ...page, involvement: filters.involvement, partition: false as const })),
    ...partitionPages.map((page) => ({ ...page, partition: true as const }))]
    .filter((page) => page.continues && page.nextCursor !== undefined);

  const handleSearchMore = async () => {
    const searchPullRequests = port.searchPullRequests;
    const page = searchPage;
    if (!searchPullRequests || !page?.nextCursor || loadingMore) return;
    setLoadingMore(true);
    const seq = requestSeqRef.current;
    try {
      const result = await searchPullRequests({ ...page.request, cursor: page.nextCursor });
      if (requestSeqRef.current !== seq) return;
      setEntries((prev) => mergeListedPullRequests([prev, buildListedPullRequests(page.project, result.items)]));
      setSearchPage({ ...page, nextCursor: result.nextCursor });
      setErrors([]);
    } catch (error) {
      if (requestSeqRef.current !== seq) return;
      setErrors([{ projectId: page.project.id, projectTitle: webT("pulls.scope.github"), cwd: page.project.workspaceRoot, ...classifyListError(error) }]);
    } finally {
      if (requestSeqRef.current === seq) setLoadingMore(false);
    }
  };
  const canLoadMore = listScope === "github" ? searchPage?.nextCursor !== undefined : continuablePages.length > 0;

  const handleLoadMore = async () => {
    if (listScope === "github") return handleSearchMore();
    const listPullRequests = port.listPullRequests;
    if (!listPullRequests || loadingMore || continuablePages.length === 0) return;
    setLoadingMore(true);
    const seq = requestSeqRef.current;
    try {
      const settled = await Promise.allSettled(
        continuablePages.map(async (page) => {
          const result = await listPullRequests({
            cwd: page.cwd,
            host: page.host,
            repository: page.repository,
            state: filters.state,
            involvement: page.involvement,
            limit: PULL_REQUEST_LIST_PAGE_LIMIT,
            ...(submittedQuery ? { query: submittedQuery } : {}),
            ...(page.nextCursor ? { cursor: page.nextCursor } : {}),
          });
          return { page, result };
        }),
      );
      if (requestSeqRef.current !== seq) return;
      const appendedBatches: ReadonlyArray<ListedPullRequest>[] = [entries];
      const updatedPageByProject = new Map(pages.map((p) => [p.projectId, p]));
      const updatedPartitions = new Map(partitionPages.map((p) => [`${p.projectId}\0${p.involvement}`, p]));
      const authoredKeys = new Set(involvementKeys?.authored);
      const reviewingKeys = new Set(involvementKeys?.reviewing);
      const succeededProjectIds = new Set<string>();
      const failedByProject = new Map<string, ProjectPullRequestError>();
      for (let i = 0; i < settled.length; i += 1) {
        const outcome = settled[i];
        const page = continuablePages[i];
        if (!outcome || !page) continue;
        if (outcome.status === "fulfilled") {
          succeededProjectIds.add(page.projectId);
          const { result } = outcome.value;
          const newEntries = buildListedPullRequests(
              { id: page.projectId, title: page.projectTitle, workspaceRoot: page.cwd },
              result.items,
            );
          appendedBatches.push(newEntries);
          if (page.partition) {
            const keys = page.involvement === "authored" ? authoredKeys : reviewingKeys;
            for (const entry of newEntries) keys.add(entry.key);
            updatedPartitions.set(`${page.projectId}\0${page.involvement}`, {
              ...page, continues: result.continues, truncated: result.truncated, nextCursor: result.nextCursor,
            });
          } else updatedPageByProject.set(page.projectId, {
            ...page,
            continues: result.continues,
            truncated: result.truncated,
            nextCursor: result.nextCursor,
          });
        } else {
          failedByProject.set(page.projectId, {
            projectId: page.projectId,
            projectTitle: page.projectTitle,
            cwd: page.cwd,
            ...classifyListError(outcome.reason),
          });
        }
      }
      setEntries(mergeListedPullRequests(appendedBatches));
      setPages([...updatedPageByProject.values()]);
      setPartitionPages([...updatedPartitions.values()]);
      if (involvementKeys) setInvolvementKeys({ authored: authoredKeys, reviewing: reviewingKeys });
      setErrors((prev) => {
        const kept = prev.filter(
          (err) => !succeededProjectIds.has(err.projectId) && !failedByProject.has(err.projectId),
        );
        return [...kept, ...failedByProject.values()];
      });
    } finally {
      if (requestSeqRef.current === seq) setLoadingMore(false);
    }
  };

  const enrichedEntries = entries.map((entry) => {
    const enrichment = enrichmentByKey[entry.key];
    if (!enrichment) return entry;
    return {
      ...entry,
      ...(enrichment.bodyExcerpt && !entry.bodyExcerpt ? { bodyExcerpt: enrichment.bodyExcerpt } : {}),
      ...(enrichment.labels && !entry.labels ? { labels: enrichment.labels } : {}),
    };
  });
  // GitHub already matched the typed text (and its repo:/org: filters) against title and body.
  const listFilters = listScope === "github" ? { ...scopedFilters, query: "" } : scopedFilters;
  const visibleEntries = sortPullRequests(filterPullRequests(enrichedEntries, listFilters), filters.sort);
  const displayGroups =
    involvementKeys !== null && filters.involvement === "all"
      ? partitionPullRequestsByInvolvement(visibleEntries, involvementKeys)
      : groupPullRequests(visibleEntries);
  orderedEntriesRef.current = displayGroups.flatMap((group) => group.entries);
  const availableHosts = extractPullRequestHosts(entries);
  const availableAuthors = extractPullRequestAuthors(entries);
  const anyNonDefaultFilter = hasAnyNonDefaultFilter(scopedFilters);
  const allNoRepoErrors =
    errors.length > 0 && errors.every((error) => isNoRepositoryError(error)) && entries.length === 0;

  const updateFilters = (patch: Partial<PullRequestScreenFilters>) => {
    const next = { ...filters, ...patch };
    setFilters(next);
    writePullRequestScreenFilters(next);
    onFiltersChange?.(next);
  };

  const resetFilters = () => {
    setFilters(DEFAULT_PULL_REQUEST_FILTERS);
    writePullRequestScreenFilters(DEFAULT_PULL_REQUEST_FILTERS);
    setSubmittedQuery("");
    onFiltersChange?.(DEFAULT_PULL_REQUEST_FILTERS);
  };

  const loadChecks = async (entry: ListedPullRequest): Promise<ReadonlyArray<PullRequestCheck>> => {
    const loaded = await port.getPullRequest({
      cwd: entry.cwd,
      pullRequest: summaryToRef(entry.summary),
      includeDetail: true,
    });
    if (!loaded.detail) throw new Error(webT("threadPr.checksLoadError"));
    return loaded.detail.checks ?? [];
  };

  const handleCloseDetail = () => {
    userDismissedDetailRef.current = true;
    setSelectedEntry(null);
    setDetailMaximized(false);
  };

  return (
    <div
      data-pulls-screen=""
      className="flex min-h-0 flex-1 overflow-hidden bg-background text-foreground"
    >
      <div
        data-pulls-list-column=""
        className={cn(
          "@container/pr-list flex min-h-0 min-w-0 flex-col overflow-hidden bg-background",
          detailMaximized && selectedEntry !== null ? "hidden" : "flex-1",
        )}
      >
        <ScrollArea className="min-h-0 flex-1">
          <WorkspacePageContainer width="expanded" className="min-h-full gap-4 pt-5 pb-10">
            <V1PullRequestsToolbar
              filters={scopedFilters}
              workspaceProjects={workspaceProjects}
              availableHosts={availableHosts}
              availableAuthors={availableAuthors}
              loading={loading}
              enabled={enabled}
              searchInputRef={searchInputRef}
              hideSearch={hideToolbarSearch}
              onUpdateFilters={updateFilters}
              onSubmitQuery={setSubmittedQuery}
              onRefresh={() => setRefreshTick((tick) => tick + 1)}
              scope={port.searchPullRequests ? listScope : undefined}
              onScopeChange={setListScope}
            />
            {listScope === "github" && searchPage && searchPage.unresolved.length > 0 ? (
              <p data-pulls-search-unresolved="" className="text-xs text-muted-foreground">
                {webT("pulls.search.unresolved", { repositories: searchPage.unresolved.join(", ") })}
              </p>
            ) : null}

            {!enabled ? (
              <Empty data-pulls-unavailable="">
                <EmptyMedia variant="icon">
                  <PullRequestGlyph.pullRequest />
                </EmptyMedia>
                <EmptyHeader>
                  <EmptyTitle>{webT("pulls.unavailableTitle")}</EmptyTitle>
                  <EmptyDescription>{webT("pulls.unavailableDescription")}</EmptyDescription>
                </EmptyHeader>
              </Empty>
            ) : projectsUnavailable !== null ? (
              <Empty data-pulls-error="">
                <EmptyMedia variant="icon">
                  <PullRequestGlyph.pullRequest />
                </EmptyMedia>
                <EmptyHeader>
                  <EmptyTitle>{webT("pulls.errorTitle")}</EmptyTitle>
                  <EmptyDescription>{projectsUnavailable}</EmptyDescription>
                </EmptyHeader>
              </Empty>
            ) : workspaceProjects.length === 0 ? (
              <Empty data-pulls-no-projects="">
                <EmptyMedia variant="icon">
                  <PullRequestGlyph.pullRequest />
                </EmptyMedia>
                <EmptyHeader>
                  <EmptyTitle>{webT("pulls.noProjectsTitle")}</EmptyTitle>
                  <EmptyDescription>{webT("pulls.noProjectsDescription")}</EmptyDescription>
                </EmptyHeader>
                <EmptyContent>
                  <Button size="sm" onClick={() => openCommandPalette({ open: "add-project" })}>
                    <PlusIcon aria-hidden className="size-3.5" />
                    <span>{webT("pulls.addProject")}</span>
                  </Button>
                </EmptyContent>
              </Empty>
            ) : (loading && !hasLoadedOnce) || (loading && entries.length === 0) ? (
              <PullRequestListSkeleton />
            ) : errors.length > 0 && visibleEntries.length === 0 && !allNoRepoErrors ? (
              <Empty data-pulls-error="">
                <EmptyMedia variant="icon">
                  <PullRequestGlyph.pullRequest />
                </EmptyMedia>
                <EmptyHeader>
                  <EmptyTitle>{webT("pulls.errorTitle")}</EmptyTitle>
                  <EmptyDescription>
                    {errors.map((err) => `${err.projectTitle}: ${err.message}`).join(" · ")}
                  </EmptyDescription>
                </EmptyHeader>
                <EmptyContent>
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={loading}
                    onClick={() => setRefreshTick((tick) => tick + 1)}
                  >
                    <RefreshIcon size="sm" refreshing={loading} />
                    <span>{webT("pulls.retry")}</span>
                  </Button>
                </EmptyContent>
              </Empty>
            ) : visibleEntries.length === 0 ? (
              <Empty data-pulls-empty="">
                <EmptyMedia variant="icon">
                  <PullRequestGlyph.pullRequest />
                </EmptyMedia>
                <EmptyHeader>
                  <EmptyTitle>
                    {allNoRepoErrors
                      ? webT("pulls.noRepoTitle")
                      : filters.query.trim().length > 0
                        ? webT("pulls.emptySearchTitle", { query: filters.query.trim() })
                        : anyNonDefaultFilter
                          ? webT("pulls.emptyFilteredTitle")
                          : webT("pulls.emptyTitle")}
                  </EmptyTitle>
                  <EmptyDescription>
                    {allNoRepoErrors
                      ? webT("pulls.noRepoDescription")
                      : filters.query.trim().length > 0
                        ? webT("pulls.emptySearchDescription")
                        : anyNonDefaultFilter
                          ? webT("pulls.emptyFilteredDescription")
                          : webT("pulls.emptyDescription")}
                  </EmptyDescription>
                </EmptyHeader>
                <div className="flex flex-wrap justify-center gap-2">
                  {anyNonDefaultFilter ? (
                    <Button size="sm" variant="outline" onClick={resetFilters}>
                      {webT("pulls.resetFilters")}
                    </Button>
                  ) : null}
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={loading}
                    onClick={() => setRefreshTick((tick) => tick + 1)}
                  >
                    <RefreshIcon size="sm" refreshing={loading} />
                    <span>{webT("pulls.checkAgain")}</span>
                  </Button>
                </div>
              </Empty>
            ) : (
              <div className="space-y-4">
                {displayGroups.map((group) => (
                  <section key={group.key} data-pulls-group={group.key} className="space-y-0.5">
                    {group.label || group.involvement ? (
                      <div className="flex items-center gap-2 px-3 pb-1 text-xs font-medium text-muted-foreground/80">
                        <LayersIcon aria-hidden className="size-3.5 shrink-0" />
                        <h2 className="shrink-0">
                          {group.involvement
                            ? webT(INVOLVEMENT_GROUP_LABEL_KEYS[group.involvement])
                            : group.label}
                        </h2>
                        <Badge variant="secondary" size="sm">
                          {group.entries.length}
                        </Badge>
                        <Separator className="min-w-2 flex-1" />
                      </div>
                    ) : null}
                    {group.entries.map((entry) => (
                      <V1PullRequestsRow
                        key={entry.key}
                        entry={entry}
                        selected={selectedEntry?.key === entry.key}
                        density={filters.density}
                        enrichment={enrichmentByKey[entry.key]}
                        onSelect={handleSelectEntry}
                        onIntent={handleRowIntent}
                        loadChecks={loadChecks}
                      />
                    ))}
                  </section>
                ))}
              </div>
            )}

            {errors.length > 0 && visibleEntries.length > 0 ? (
              <div
                data-pulls-partial-error=""
                className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-warning/30 bg-warning-surface px-3 py-2 text-xs"
              >
                <span>
                  {errors.map((err) => `${err.projectTitle}: ${err.message}`).join(" · ")}
                </span>
                <Button
                  size="xs"
                  variant="outline"
                  disabled={loading}
                  onClick={() => setRefreshTick((tick) => tick + 1)}
                >
                  {webT("pulls.retry")}
                </Button>
              </div>
            ) : null}

            {canLoadMore ? (
              <div className="flex justify-center py-2 text-xs text-muted-foreground">
                {loadingMore ? (
                  <span className="inline-flex items-center gap-2">
                    <Spinner aria-hidden size="sm" />
                    <span>{webT("pulls.loadingMore")}</span>
                  </span>
                ) : (
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={loading}
                    onClick={() => void handleLoadMore()}
                  >
                    {webT("pulls.loadMore")}
                  </Button>
                )}
              </div>
            ) : [...pages, ...partitionPages].some((page) => page.truncated) && entries.length > 0 ? (
              <div
                data-pulls-truncated-notice=""
                className="flex justify-center py-2 text-xs text-muted-foreground"
              >
                <span>{webT("pulls.narrowSearchForMore")}</span>
              </div>
            ) : null}
          </WorkspacePageContainer>
        </ScrollArea>
      </div>

      {selectedEntry !== null ? (
        <aside
          data-pulls-detail-pane=""
          aria-label={webT("pulls.detailPaneAria", {
            repository: selectedEntry.summary.repository,
            number: selectedEntry.summary.number,
          })}
          className={cn(
            "flex min-h-0 flex-col border-l border-border/60 bg-background",
            detailMaximized ? "flex-1" : "w-1/2 min-w-[360px] max-w-[720px] shrink-0",
          )}
        >
          <div className="flex items-center justify-end gap-1 border-b border-border/60 px-2.5 py-1.5">
            <Tooltip>
              <TooltipTrigger
                render={
                  <Button
                    size="icon-xs"
                    variant="ghost"
                    aria-label={
                      detailMaximized ? webT("pulls.restoreDetail") : webT("pulls.maximizeDetail")
                    }
                    onClick={() => setDetailMaximized((value) => !value)}
                  />
                }
              >
                {detailMaximized ? (
                  <MinimizeIcon aria-hidden className="size-3.5" />
                ) : (
                  <MaximizeIcon aria-hidden className="size-3.5" />
                )}
              </TooltipTrigger>
              <TooltipPopup side="bottom">
                {detailMaximized ? webT("pulls.restoreDetail") : webT("pulls.maximizeDetail")}
              </TooltipPopup>
            </Tooltip>
            <Tooltip>
              <TooltipTrigger
                render={
                  <Button
                    size="icon-xs"
                    variant="ghost"
                    aria-label={webT("pulls.closeDetail")}
                    onClick={handleCloseDetail}
                  />
                }
              >
                <XIcon aria-hidden className="size-3.5" />
              </TooltipTrigger>
              <TooltipPopup side="bottom">{webT("pulls.closeDetail")}</TooltipPopup>
            </Tooltip>
          </div>
          <V1PullRequestDetailSurface
            key={selectedEntry.key}
            threadId={null}
            cwd={selectedEntry.cwd}
            reference={summaryToRef(selectedEntry.summary)}
            detailTab={detailTab}
            visible
            onChangeDetailTab={setDetailTab}
            onBackToList={handleCloseDetail}
            onDetailLoaded={(detail) => hydrateFromDetail(selectedEntry.key, detail)}
            fallbackLabels={enrichmentByKey[selectedEntry.key]?.labels ?? selectedEntry.labels}
          />
        </aside>
      ) : null}
    </div>
  );
}
