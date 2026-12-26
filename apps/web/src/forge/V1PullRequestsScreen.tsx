import { useLatestRef } from "../lib/useLatest";
// Full-screen Pull Requests inbox and split detail reader for GOAT 2's `/pull-requests` route (`mode: "pulls"`).
import { useEffect, useRef, useState, type RefObject } from "react";
import type { Project, PullRequestCheck, PullRequestDetail, PullRequestDetailTab } from "@goat2/contracts-rs";
import { LayersIcon, PlusIcon } from "../components/solar";
import { isCommandPaletteOpen, openCommandPalette } from "../commandPaletteBus";
import { PullRequestGlyph } from "../components/pullRequest/pullRequestIcons";
import { WorkspacePageContainer } from "../components/WorkspacePageContainer";
import { Badge } from "../components/ui/badge";
import { Button } from "../components/ui/button";
import {
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "../components/ui/empty";
import { RefreshIcon } from "../components/ui/refresh-icon";
import { ScrollArea } from "../components/ui/scroll-area";
import { Separator } from "../components/ui/separator";
import { Spinner } from "../components/ui/spinner";
import { cn } from "../lib/utils";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { summaryToRef, useForgePort, usePortSupport } from "./forgePort.ts";
import { usePullRequestPushRows } from "./pullRequestPushRows.ts";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface.tsx";
import { V1IssuesScreen, type IssueListFilters } from "./V1IssuesScreen.tsx";
import { PullRequestListSkeleton, V1PullRequestsRow } from "./V1PullRequestsRow.tsx";
import { COMPACT_LABEL_CLASS, V1PullRequestsToolbar } from "./V1PullRequestsToolbar.tsx";
import { ForgeListViewSwitch } from "./ForgeListViewSwitch.tsx";
import { PullsNotKnownYet } from "./PullsNotKnownYet.tsx";
import { useForgeKnown } from "./useForgeKnown.ts";
import { PullsDetailPaneControls } from "./PullsDetailPaneControls.tsx";
import { IssueCreatedNotice, NewIssueButton, type CreatedIssue } from "./IssueWriteControls.tsx";
import { issueExecutor, issueRepositoriesForPages, useIssueWrite } from "./issueWritePort.ts";
import { useGitHubPullRequestSearch } from "./useGitHubPullRequestSearch.ts";
import {
  availablePullRequestInvolvement, buildListedPullRequests,
  classifyListError,
  dedupeWorkspaceProjects,
  DEFAULT_PULL_REQUEST_FILTERS,
  extractPullRequestAuthors,
  extractPullRequestExcerpt,
  extractPullRequestHosts,
  filterPullRequests,
  groupPullRequests,
  hasAnyNonDefaultFilter, hasUnavailableLabelFilter,
  isNoRepositoryError, isWideSplitViewport,
  mergeExternalPullRequestFilters,
  mergeListedPullRequests,
  partitionPullRequestsByInvolvement,
  PULL_REQUEST_LIST_PAGE_LIMIT,
  readPullRequestScreenFilters,
  serverListFilterArgs, serverAdvancedListFilterArgs, serverFilterSnapshot,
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

const INITIAL_EXCERPT_PREFETCH_COUNT = 5;
const INTENT_PREFETCH_DELAY_MS = 120;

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
export interface V1PullRequestsScreenProps {
  readonly projects: ReadonlyArray<Pick<Project, "id" | "title" | "workspaceRoot" | "archivedAt" | "deletedAt"> & Partial<Pick<Project, "repositoryIdentity">>>;
  readonly projectsUnavailable: string | null;
  /** False until the host has listed its projects. */
  readonly projectsLoaded?: boolean | undefined;
  readonly onRetryProjects?: (() => void) | undefined;
  readonly externalFilters?: PullRequestExternalFilterPatch | undefined;
  readonly externalFiltersVersion?: number | undefined;
  readonly externalSubmitVersion?: number | undefined;
  readonly onFiltersChange?: ((filters: PullRequestScreenFilters) => void) | undefined;
  readonly hideToolbarSearch?: boolean | undefined;
  readonly externalSearchInputRef?: RefObject<HTMLInputElement | null> | undefined;
  /** The issues side of the page when a sidebar owns it: whether it shows, and its repository, search and status. */
  readonly issues?: {
    readonly shown: boolean;
    readonly onShownChange: (shown: boolean) => void;
    readonly filters: IssueListFilters;
    readonly onFiltersChange: (filters: IssueListFilters) => void;
  } | undefined;
}

export function V1PullRequestsScreen(props: V1PullRequestsScreenProps) {
  // Ownership can change without unmounting the route. Do not paint an old project's
  // selection, filters, or PR details for one render while the new read starts.
  const scope = JSON.stringify(props.projects.map((p) => [p.id, p.workspaceRoot, p.archivedAt, p.deletedAt]).sort());
  return <ScopedPullRequestsScreen key={scope} {...props} />;
}

function ScopedPullRequestsScreen({
  projects, projectsUnavailable, projectsLoaded = true, onRetryProjects, externalFilters, externalFiltersVersion, externalSubmitVersion,
  onFiltersChange, hideToolbarSearch = false, externalSearchInputRef, issues,
}: V1PullRequestsScreenProps) {
  const webT = useWebT();
  const client = useOptionalHostClient();
  const { port, enabled, reconnecting, version, listVersion } = useForgePort(client);
  const known = useForgeKnown(client);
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
  // ratchet-allow react-effect-hooks -- persists filter changes and capability resets to localStorage outside render
  useEffect(() => {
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
  usePullRequestPushRows(port, setEntries);
  const [involvementKeys, setInvolvementKeys] = useState<PullRequestInvolvementKeys | null>(null);
  const [pages, setPages] = useState<ReadonlyArray<ProjectPullRequestPageState>>([]);
  const [partitionPages, setPartitionPages] = useState<ReadonlyArray<PartitionPage>>([]);
  const [errors, setErrors] = useState<ReadonlyArray<ProjectPullRequestError>>([]);
  const [loading, setLoading] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [hasLoadedOnce, setHasLoadedOnce] = useState(false);
  const [refreshTick, setRefreshTick] = useState(0);

  const [selectedEntry, setSelectedEntry] = useState<ListedPullRequest | null>(null);
  const [ownShowIssues, setOwnShowIssues] = useState(false);
  const showIssues = issues?.shown ?? ownShowIssues;
  const setShowIssues = issues?.onShownChange ?? setOwnShowIssues;
  const [createdIssue, setCreatedIssue] = useState<CreatedIssue | null>(null);
  const [detailTab, setDetailTab] = useState<PullRequestDetailTab>("summary");
  const [detailMaximized, setDetailMaximized] = useState(false);
  const [enrichmentByKey, setEnrichmentByKey] = useState<Record<string, PullRequestRowEnrichment>>({});
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const externalSearchRefHolder = useLatestRef(externalSearchInputRef);
  const requestSeqRef = useRef(0);
  const search = useGitHubPullRequestSearch(port, { setEntries, setErrors, setLoading, setLoadingMore, setHasLoadedOnce }, requestSeqRef);
  // Read through the port's store: a plain call in render would be cached by the port's identity once compiled.
  const supportsListInvolvement = usePortSupport(port, (current) => current.supportsPullRequestListInvolvement?.());
  const issueWrite = useIssueWrite(port);
  const availableInvolvement = availablePullRequestInvolvement(effectiveFilters.involvement, supportsListInvolvement, search.scope === "github");
  if (availableInvolvement !== effectiveFilters.involvement) setFilters({ ...effectiveFilters, involvement: availableInvolvement });
  const userDismissedDetailRef = useRef(false);
  const selectedEntryRef = useLatestRef(selectedEntry);
  const detailMaximizedRef = useLatestRef(detailMaximized);
  const prefetchedDetailKeysRef = useRef(new Set<string>());
  const prefetchedLabelKeysRef = useRef(new Set<string>());
  const intentTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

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
    if (entry.labels === undefined && !prefetchedLabelKeysRef.current.has(entry.key)) {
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

  const handleRowIntentRef = useLatestRef(handleRowIntent);

  // ratchet-allow react-effect-hooks -- debounces search query changes before querying host pull_request_list
  useEffect(() => {
    const trimmed = filters.query.trim();
    if (trimmed === submittedQuery) return;
    const timer = setTimeout(() => setSubmittedQuery(trimmed), 220);
    return () => clearTimeout(timer);
  }, [filters.query, submittedQuery]);

  // ratchet-allow react-effect-hooks -- queries host pull_request_list across registered workspace projects when scope or filters change
  useEffect(() => {
    const seq = ++requestSeqRef.current;
    if (reconnecting && !enabled && projectsUnavailable === null && workspaceProjects.length > 0) {
      setLoading(false);
      setLoadingMore(false);
      return;
    }
    prefetchedDetailKeysRef.current.clear();
    prefetchedLabelKeysRef.current.clear();
    setEnrichmentByKey({});
    setLoadingMore(false);
    setInvolvementKeys(null);
    setPartitionPages([]);
    if (!enabled || projectsUnavailable !== null || workspaceProjects.length === 0) {
      setSelectedEntry(null);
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

    // All of GitHub: one search across every repository the host's account can see (lane L5).
    const cancelSearch = search.start(seq, targets[0], submittedQuery, filters.involvement, filters.state, PULL_REQUEST_LIST_PAGE_LIMIT);
    if (cancelSearch) return (setPages([]), cancelSearch);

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
          ...serverListFilterArgs(filters, port.supportsPullRequestListFilters?.() === true),
          ...serverAdvancedListFilterArgs(filters, port.supportsPullRequestAdvancedListFilters?.() === true),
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
          batches.push(buildListedPullRequests(project, result.items, serverFilterSnapshot(filters, result.serverFilteredFields)));
          const [authored, reviewing] = partitions ?? [];
          if (authored?.status === "fulfilled" && reviewing?.status === "fulfilled") {
            const authoredEntries = buildListedPullRequests(project, authored.value.items, serverFilterSnapshot(filters, authored.value.serverFilteredFields));
            const reviewingEntries = buildListedPullRequests(project, reviewing.value.items, serverFilterSnapshot(filters, reviewing.value.serverFilteredFields));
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
      if (mergedEntries.length === 0) setSelectedEntry(null);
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
    reconnecting,
    projectsUnavailable,
    projectScopeKey,
    scopedProjectId,
    filters.state,
    filters.involvement,
    filters.author,
    filters.draft, filters.review, filters.checks, filters.label,
    submittedQuery,
    refreshTick,
    listVersion,
    port,
    search.active,
  ]);

  const continuablePages = [...pages.map((page) => ({ ...page, involvement: filters.involvement, partition: false as const })),
    ...partitionPages.map((page) => ({ ...page, partition: true as const }))]
    .filter((page) => page.continues && page.nextCursor !== undefined);

  const canLoadMore = search.active ? search.canLoadMore : continuablePages.length > 0;

  const handleLoadMore = async () => {
    if (search.active) return search.loadMore(loadingMore);
    const listPullRequests = port.listPullRequests;
    if (!listPullRequests || loadingMore || continuablePages.length === 0) return;
    setLoadingMore(true);
    const seq = requestSeqRef.current;
    await (async () => {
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
            ...serverListFilterArgs(filters, port.supportsPullRequestListFilters?.() === true),
          ...serverAdvancedListFilterArgs(filters, port.supportsPullRequestAdvancedListFilters?.() === true),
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
              result.items, serverFilterSnapshot(filters, result.serverFilteredFields),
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
    })().finally(() => {
      if (requestSeqRef.current === seq) setLoadingMore(false);
    });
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
  // GitHub already matched the typed text, and search rows belong to no project.
  const listFilters = search.active ? { ...scopedFilters, query: "", projectId: "" } : scopedFilters;
  const labelsUnavailable = hasUnavailableLabelFilter(enrichedEntries, listFilters);
  const visibleEntries = sortPullRequests(filterPullRequests(enrichedEntries, listFilters), filters.sort);
  const displayGroups =
    involvementKeys !== null && filters.involvement === "all"
      ? partitionPullRequestsByInvolvement(visibleEntries, involvementKeys)
      : groupPullRequests(visibleEntries);
  const orderedEntriesRef = useLatestRef<ReadonlyArray<ListedPullRequest>>(displayGroups.flatMap((group) => group.entries));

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
      // In a text field Escape leaves the field; the next one closes the pane.
      if (event.key === "Escape" && selectedEntryRef.current !== null && isEditableKeyboardTarget(event.target)) {
        event.preventDefault();
        (event.target as HTMLElement).blur();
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

  if (showIssues) return <V1IssuesScreen port={port} projects={workspaceProjects} repositories={issueRepositoriesForPages(pages, projects, workspaceProjects)} version={version} onBack={() => setShowIssues(false)} {...(issues ? { filters: issues.filters, onFiltersChange: issues.onFiltersChange, submitVersion: externalSubmitVersion } : {})} />;
  return (
    <div
      data-pulls-screen=""
      inert={reconnecting || undefined}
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
              filters={scopedFilters} supportsListInvolvement={supportsListInvolvement}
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
              scope={search.scope}
              onScopeChange={(scope) => { if (scope === "github" && (filters.involvement === "assigned" || filters.involvement === "mentions")) updateFilters({ involvement: "all" }); search.setScope(scope); }}
              leading={<ForgeListViewSwitch view="pulls" onChange={() => setShowIssues(true)} />}
              trailing={issueWrite.shown ? <NewIssueButton place="pulls" online={issueWrite.online} repositories={issueRepositoriesForPages(pages, projects, workspaceProjects)} execute={issueExecutor(port)} labelClassName={COMPACT_LABEL_CLASS} inlineNotice={false} onCreated={setCreatedIssue} /> : null}
            />
            {createdIssue ? <IssueCreatedNotice issue={createdIssue} /> : null}
            {labelsUnavailable ? <p data-pulls-label-unavailable="" role="status" className="text-sm text-muted-foreground">{webT("pulls.filter.labelUnavailable")}</p> : null}
            {search.unresolved.length > 0 ? (
              <p data-pulls-search-unresolved="" className="text-xs text-muted-foreground">
                {webT("pulls.search.unresolved", { repositories: search.unresolved.join(", ") })}
              </p>
            ) : null}

            {!reconnecting && !known && !enabled ? <PullsNotKnownYet client={client} /> : !enabled && !reconnecting ? (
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
                {onRetryProjects ? <EmptyContent><Button size="sm" variant="outline" data-pulls-projects-retry="" onClick={onRetryProjects}>{webT("pulls.retry")}</Button></EmptyContent> : null}
              </Empty>
            ) : workspaceProjects.length === 0 && !projectsLoaded ? <PullsNotKnownYet client={client} /> : workspaceProjects.length === 0 ? (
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
            ) : visibleEntries.length === 0 && labelsUnavailable ? null : visibleEntries.length === 0 ? (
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
                        <Badge variant="secondary" className="text-[length:max(12px,0.75rem)] sm:text-[length:max(12px,0.75rem)]">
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
            ) : (search.active ? search.truncated : [...pages, ...partitionPages].some((page) => page.truncated)) && entries.length > 0 ? (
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
            headerInset="page"
            paneControls={<PullsDetailPaneControls maximized={detailMaximized} onToggleMaximized={() => setDetailMaximized((value) => !value)} onClose={handleCloseDetail} />}
          />
        </aside>
      ) : null}
    </div>
  );
}
