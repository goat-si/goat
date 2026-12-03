// Full-screen Pull Requests view for GOAT 2's dedicated `/pull-requests` route (`mode: "pulls"`).
// Adapted from GOAT 1 `apps/web/src/components/pullRequest/{PullRequestsPage,PullRequestsColumn,PullRequestRow,PullRequestListEmptyState,PullRequestsUnavailableState}.tsx`
// (T3 Code / goat-si, MIT) using GOAT 2 design tokens, `@goat2/contracts-rs` `pull_request_list` /
// `pull_request_get` / `subscribe_pull_request`, and `V1PullRequestDetailSurface`.
import { useEffect, useRef, useState } from "react";
import type { Project, PullRequestDetailTab } from "@goat2/contracts-rs";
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
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface.tsx";
import { PullRequestListSkeleton, V1PullRequestsRow } from "./V1PullRequestsRow.tsx";
import { V1PullRequestsToolbar } from "./V1PullRequestsToolbar.tsx";
import {
  buildListedPullRequests,
  classifyListError,
  dedupeWorkspaceProjects,
  DEFAULT_PULL_REQUEST_FILTERS,
  extractPullRequestHosts,
  filterPullRequests,
  groupPullRequests,
  hasAnyNonDefaultFilter,
  isNoRepositoryError,
  mergeListedPullRequests,
  PULL_REQUEST_LIST_PAGE_LIMIT,
  sortPullRequests,
  type ListedPullRequest,
  type ProjectPullRequestError,
  type ProjectPullRequestPageState,
  type PullRequestScreenFilters,
} from "./pullRequestsScreen.logic.ts";

export interface V1PullRequestsScreenProps {
  readonly projects: ReadonlyArray<
    Pick<Project, "id" | "title" | "workspaceRoot" | "archivedAt" | "deletedAt">
  >;
  readonly projectsUnavailable: string | null;
}

export function V1PullRequestsScreen({
  projects,
  projectsUnavailable,
}: V1PullRequestsScreenProps) {
  const webT = useWebT();
  const client = useOptionalHostClient();
  const { port, enabled, version } = useForgePort(client);
  const workspaceProjects = dedupeWorkspaceProjects(projects);
  const projectScopeKey = workspaceProjects.map((p) => `${p.id}\0${p.workspaceRoot}`).join("|");

  const [filters, setFilters] = useState<PullRequestScreenFilters>(DEFAULT_PULL_REQUEST_FILTERS);
  const [submittedQuery, setSubmittedQuery] = useState("");
  const [entries, setEntries] = useState<ReadonlyArray<ListedPullRequest>>([]);
  const [pages, setPages] = useState<ReadonlyArray<ProjectPullRequestPageState>>([]);
  const [errors, setErrors] = useState<ReadonlyArray<ProjectPullRequestError>>([]);
  const [loading, setLoading] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [hasLoadedOnce, setHasLoadedOnce] = useState(false);
  const [refreshTick, setRefreshTick] = useState(0);

  const [selectedEntry, setSelectedEntry] = useState<ListedPullRequest | null>(null);
  const [detailTab, setDetailTab] = useState<PullRequestDetailTab>("summary");
  const [detailMaximized, setDetailMaximized] = useState(false);

  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const requestSeqRef = useRef(0);

  // ratchet-allow react-effect-hooks -- debounces search query changes before querying host pull_request_list
  useEffect(() => {
    const trimmed = filters.query.trim();
    if (trimmed === submittedQuery) return;
    const timer = setTimeout(() => setSubmittedQuery(trimmed), 220);
    return () => clearTimeout(timer);
  }, [filters.query, submittedQuery]);

  // ratchet-allow react-effect-hooks -- binds Cmd/Ctrl+F to focus search and Escape to close detail pane before route-level back
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing) return;
      if (
        (event.metaKey || event.ctrlKey) &&
        !event.altKey &&
        !event.shiftKey &&
        event.key.toLowerCase() === "f" &&
        !detailMaximized
      ) {
        event.preventDefault();
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
        return;
      }
      if (event.key === "Escape" && !event.repeat && selectedEntry !== null) {
        if (
          isCommandPaletteOpen() ||
          document.querySelector('[role="dialog"], [data-command-palette-open="true"], [data-popup][data-open]')
        ) {
          return;
        }
        event.preventDefault();
        event.stopPropagation();
        setSelectedEntry(null);
        setDetailMaximized(false);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [detailMaximized, selectedEntry]);

  // ratchet-allow react-effect-hooks -- queries host pull_request_list across registered workspace projects when scope or filters change
  useEffect(() => {
    const seq = ++requestSeqRef.current;
    setLoadingMore(false);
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

    const targets = filters.projectId
      ? workspaceProjects.filter((project) => project.id === filters.projectId)
      : workspaceProjects;
    if (targets.length === 0) {
      setEntries([]);
      setPages([]);
      setErrors([]);
      setLoading(false);
      setHasLoadedOnce(true);
      return;
    }

    let cancelled = false;
    setLoading(true);
    void Promise.allSettled(
      targets.map(async (project) => {
        const result = await listPullRequests({
          cwd: project.workspaceRoot,
          state: filters.state,
          involvement: filters.involvement,
          limit: PULL_REQUEST_LIST_PAGE_LIMIT,
          ...(submittedQuery ? { query: submittedQuery } : {}),
        });
        return { project, result };
      }),
    ).then((settled) => {
      if (cancelled || requestSeqRef.current !== seq) return;
      const batches: ReadonlyArray<ListedPullRequest>[] = [];
      const nextPages: ProjectPullRequestPageState[] = [];
      const nextErrors: ProjectPullRequestError[] = [];
      let repoProjectCount = 0;

      for (let i = 0; i < settled.length; i += 1) {
        const outcome = settled[i];
        const project = targets[i];
        if (!outcome || !project) continue;
        if (outcome.status === "fulfilled") {
          repoProjectCount += 1;
          const { result } = outcome.value;
          batches.push(buildListedPullRequests(project, result.items));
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

      setEntries(mergeListedPullRequests(batches));
      setPages(nextPages);
      setErrors(surfacedErrors);
      setLoading(false);
      setHasLoadedOnce(true);
    });

    return () => {
      cancelled = true;
    };
  }, [
    enabled,
    projectsUnavailable,
    projectScopeKey,
    filters.projectId,
    filters.state,
    filters.involvement,
    submittedQuery,
    refreshTick,
    version,
    port,
  ]);

  const continuablePages = pages.filter((page) => page.continues && page.nextCursor !== undefined);

  const handleLoadMore = async () => {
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
            involvement: filters.involvement,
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
      const succeededProjectIds = new Set<string>();
      const failedByProject = new Map<string, ProjectPullRequestError>();
      for (let i = 0; i < settled.length; i += 1) {
        const outcome = settled[i];
        const page = continuablePages[i];
        if (!outcome || !page) continue;
        if (outcome.status === "fulfilled") {
          succeededProjectIds.add(page.projectId);
          const { result } = outcome.value;
          appendedBatches.push(
            buildListedPullRequests(
              { id: page.projectId, title: page.projectTitle, workspaceRoot: page.cwd },
              result.items,
            ),
          );
          updatedPageByProject.set(page.projectId, {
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

  const visibleEntries = sortPullRequests(filterPullRequests(entries, filters), filters.sort);
  const displayGroups = groupPullRequests(visibleEntries);
  const availableHosts = extractPullRequestHosts(entries);
  const anyNonDefaultFilter = hasAnyNonDefaultFilter(filters);
  const allNoRepoErrors =
    errors.length > 0 && errors.every((error) => isNoRepositoryError(error)) && entries.length === 0;

  const updateFilters = (patch: Partial<PullRequestScreenFilters>) => {
    setFilters((prev) => ({ ...prev, ...patch }));
  };

  const resetFilters = () => {
    setFilters(DEFAULT_PULL_REQUEST_FILTERS);
    setSubmittedQuery("");
  };

  const handleCloseDetail = () => {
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
              filters={filters}
              workspaceProjects={workspaceProjects}
              availableHosts={availableHosts}
              loading={loading}
              enabled={enabled}
              searchInputRef={searchInputRef}
              onUpdateFilters={updateFilters}
              onSubmitQuery={setSubmittedQuery}
              onRefresh={() => setRefreshTick((tick) => tick + 1)}
            />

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
                  <section key={group.key} className="space-y-0.5">
                    {group.label ? (
                      <div className="flex items-center gap-2 px-3 pb-1 text-xs font-medium text-muted-foreground/80">
                        <LayersIcon aria-hidden className="size-3.5 shrink-0" />
                        <h2 className="shrink-0">{group.label}</h2>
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
                        onSelect={setSelectedEntry}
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

            {continuablePages.length > 0 && entries.length > 0 ? (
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
            ) : pages.some((page) => page.truncated) && entries.length > 0 ? (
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
          />
        </aside>
      ) : null}
    </div>
  );
}
