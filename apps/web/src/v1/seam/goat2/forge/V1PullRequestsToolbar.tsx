// Toolbar for GOAT 2's full-screen Pull Requests route (`V1PullRequestsScreen`).
// Adapted from GOAT 1 `PullRequestsColumn.tsx` and `PullRequestListFilters.tsx` (T3 Code / goat-si, MIT).
import type { RefObject } from "react";
import type { PullRequestInvolvement, PullRequestListState } from "@goat2/contracts-rs";
import {
  ArrowDownUpIcon,
  EyeIcon,
  LayersIcon,
  ListFilterIcon,
  PenLineIcon,
  SearchIcon,
  XIcon,
} from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { Input } from "../../../components/ui/input";
import { Popover, PopoverPopup, PopoverTrigger } from "../../../components/ui/popover";
import { RefreshIcon } from "../../../components/ui/refresh-icon";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { cn } from "../../../lib/utils";
import { useWebT, type WebTranslationKey } from "../../../../i18n/index.ts";
import {
  hasSecondaryFilters,
  type PullRequestChecksFilter,
  type PullRequestDraftFilter,
  type PullRequestReviewFilter,
  type PullRequestScreenFilters,
  type PullRequestSortOption,
  type WorkspacePullRequestProject,
} from "./pullRequestsScreen.logic.ts";

const STATE_OPTIONS: ReadonlyArray<{
  readonly value: PullRequestListState;
  readonly labelKey: WebTranslationKey;
}> = [
  { value: "open", labelKey: "threadPr.state.open" },
  { value: "closed", labelKey: "threadPr.state.closed" },
  { value: "merged", labelKey: "threadPr.state.merged" },
  { value: "all", labelKey: "threadPr.state.all" },
];

const INVOLVEMENT_OPTIONS: ReadonlyArray<{
  readonly value: PullRequestInvolvement;
  readonly labelKey: WebTranslationKey;
  readonly Icon: typeof LayersIcon;
}> = [
  { value: "all", labelKey: "pulls.involvement.all", Icon: LayersIcon },
  { value: "reviewing", labelKey: "pulls.involvement.reviewing", Icon: EyeIcon },
  { value: "authored", labelKey: "pulls.involvement.authored", Icon: PenLineIcon },
];

const SORT_OPTIONS: ReadonlyArray<{
  readonly value: PullRequestSortOption;
  readonly labelKey: WebTranslationKey;
}> = [
  { value: "ready", labelKey: "pulls.sort.ready" },
  { value: "blocked", labelKey: "pulls.sort.blocked" },
  { value: "updated", labelKey: "pulls.sort.updated" },
  { value: "newest", labelKey: "pulls.sort.newest" },
  { value: "oldest", labelKey: "pulls.sort.oldest" },
  { value: "largest", labelKey: "pulls.sort.largest" },
  { value: "smallest", labelKey: "pulls.sort.smallest" },
];

const DRAFT_OPTIONS: ReadonlyArray<{
  readonly value: PullRequestDraftFilter;
  readonly labelKey: WebTranslationKey;
}> = [
  { value: "all", labelKey: "pulls.filter.any" },
  { value: "hide", labelKey: "pulls.filter.draftHide" },
  { value: "only", labelKey: "pulls.filter.draftOnly" },
];

const REVIEW_OPTIONS: ReadonlyArray<{
  readonly value: PullRequestReviewFilter;
  readonly labelKey: WebTranslationKey;
}> = [
  { value: "all", labelKey: "pulls.filter.any" },
  { value: "approved", labelKey: "pulls.filter.reviewApproved" },
  { value: "changes-requested", labelKey: "pulls.filter.reviewChangesRequested" },
  { value: "review-required", labelKey: "pulls.filter.reviewRequired" },
  { value: "none", labelKey: "pulls.filter.reviewNone" },
];

const CHECKS_OPTIONS: ReadonlyArray<{
  readonly value: PullRequestChecksFilter;
  readonly labelKey: WebTranslationKey;
}> = [
  { value: "all", labelKey: "pulls.filter.any" },
  { value: "passing", labelKey: "pulls.filter.checksPassing" },
  { value: "failing", labelKey: "pulls.filter.checksFailing" },
  { value: "pending", labelKey: "pulls.filter.checksPending" },
];

export interface V1PullRequestsToolbarProps {
  readonly filters: PullRequestScreenFilters;
  readonly workspaceProjects: ReadonlyArray<WorkspacePullRequestProject>;
  readonly availableHosts: ReadonlyArray<string>;
  readonly availableAuthors: ReadonlyArray<string>;
  readonly loading: boolean;
  readonly enabled: boolean;
  readonly searchInputRef: RefObject<HTMLInputElement | null>;
  readonly onUpdateFilters: (patch: Partial<PullRequestScreenFilters>) => void;
  readonly onSubmitQuery: (query: string) => void;
  readonly onRefresh: () => void;
}

export function V1PullRequestsToolbar({
  filters,
  workspaceProjects,
  availableHosts,
  availableAuthors,
  loading,
  enabled,
  searchInputRef,
  onUpdateFilters,
  onSubmitQuery,
  onRefresh,
}: V1PullRequestsToolbarProps) {
  const webT = useWebT();
  const secondaryFilterActive = hasSecondaryFilters(filters);
  const authorChoices =
    filters.author && !availableAuthors.some((login) => login.toLowerCase() === filters.author.toLowerCase())
      ? [filters.author, ...availableAuthors]
      : availableAuthors;

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center gap-2">
        <div className="relative min-w-48 flex-1">
          <SearchIcon
            aria-hidden
            className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground"
          />
          <Input
            ref={searchInputRef}
            aria-label={webT("pulls.searchAria")}
            value={filters.query}
            onChange={(event) => onUpdateFilters({ query: event.target.value })}
            onKeyDown={(event) => {
              if (event.key === "Enter") {
                onSubmitQuery(filters.query.trim());
              } else if (event.key === "Escape" && filters.query.length > 0) {
                event.preventDefault();
                event.stopPropagation();
                onUpdateFilters({ query: "" });
                onSubmitQuery("");
              }
            }}
            placeholder={webT("pulls.searchPlaceholder")}
            size="sm"
            className="pl-8 pr-7"
          />
          {filters.query.length > 0 ? (
            <button
              type="button"
              aria-label={webT("pulls.clearSearch")}
              onClick={() => {
                onUpdateFilters({ query: "" });
                onSubmitQuery("");
              }}
              className="absolute top-1/2 right-1.5 inline-flex size-5 -translate-y-1/2 cursor-pointer items-center justify-center rounded text-muted-foreground hover:bg-accent hover:text-foreground"
            >
              <XIcon aria-hidden className="size-3" />
            </button>
          ) : null}
        </div>

        <label className="inline-flex items-center gap-1.5 rounded-md border border-border/70 bg-background px-2 py-1 text-xs text-muted-foreground">
          <ArrowDownUpIcon aria-hidden className="size-3.5 shrink-0" />
          <select
            aria-label={webT("pulls.sortAria")}
            value={filters.sort}
            onChange={(event) =>
              onUpdateFilters({ sort: event.target.value as PullRequestSortOption })
            }
            className="cursor-pointer bg-transparent text-xs text-foreground outline-hidden"
          >
            {SORT_OPTIONS.map((option) => (
              <option key={option.value} value={option.value}>
                {webT(option.labelKey)}
              </option>
            ))}
          </select>
        </label>

        <Popover>
          <PopoverTrigger
            render={
              <Button
                size="sm"
                variant={secondaryFilterActive ? "secondary" : "outline"}
                aria-label={webT("pulls.filtersAria")}
              />
            }
          >
            <ListFilterIcon aria-hidden className="size-3.5" />
            <span>{webT("pulls.filters")}</span>
          </PopoverTrigger>
          <PopoverPopup align="end" className="w-72 p-3">
            <div className="space-y-3 text-xs">
              {workspaceProjects.length > 1 ? (
                <label className="flex flex-col gap-1">
                  <span className="font-medium text-muted-foreground">
                    {webT("pulls.filter.project")}
                  </span>
                  <select
                    aria-label={webT("pulls.filter.project")}
                    value={filters.projectId}
                    onChange={(event) => onUpdateFilters({ projectId: event.target.value })}
                    className="h-7 rounded-md border border-border bg-background px-2 text-xs text-foreground"
                  >
                    <option value="">{webT("pulls.filter.allProjects")}</option>
                    {workspaceProjects.map((project) => (
                      <option key={project.id} value={project.id}>
                        {project.title}
                      </option>
                    ))}
                  </select>
                </label>
              ) : null}

              {availableHosts.length > 1 ? (
                <label className="flex flex-col gap-1">
                  <span className="font-medium text-muted-foreground">
                    {webT("pulls.filter.host")}
                  </span>
                  <select
                    aria-label={webT("pulls.filter.host")}
                    value={filters.host}
                    onChange={(event) => onUpdateFilters({ host: event.target.value })}
                    className="h-7 rounded-md border border-border bg-background px-2 text-xs text-foreground"
                  >
                    <option value="">{webT("pulls.filter.allHosts")}</option>
                    {availableHosts.map((host) => (
                      <option key={host} value={host}>
                        {host}
                      </option>
                    ))}
                  </select>
                </label>
              ) : null}

              {authorChoices.length > 0 ? (
                <label className="flex flex-col gap-1">
                  <span className="font-medium text-muted-foreground">
                    {webT("pulls.filter.author")}
                  </span>
                  <select
                    aria-label={webT("pulls.filter.author")}
                    value={filters.author}
                    onChange={(event) => onUpdateFilters({ author: event.target.value })}
                    className="h-7 rounded-md border border-border bg-background px-2 text-xs text-foreground"
                  >
                    <option value="">{webT("pulls.filter.allAuthors")}</option>
                    {authorChoices.map((login) => (
                      <option key={login} value={login}>
                        @{login}
                      </option>
                    ))}
                  </select>
                </label>
              ) : null}

              <label className="flex flex-col gap-1">
                <span className="font-medium text-muted-foreground">
                  {webT("pulls.filter.draft")}
                </span>
                <select
                  aria-label={webT("pulls.filter.draft")}
                  value={filters.draft}
                  onChange={(event) =>
                    onUpdateFilters({ draft: event.target.value as PullRequestDraftFilter })
                  }
                  className="h-7 rounded-md border border-border bg-background px-2 text-xs text-foreground"
                >
                  {DRAFT_OPTIONS.map((option) => (
                    <option key={option.value} value={option.value}>
                      {webT(option.labelKey)}
                    </option>
                  ))}
                </select>
              </label>

              <label className="flex flex-col gap-1">
                <span className="font-medium text-muted-foreground">
                  {webT("pulls.filter.review")}
                </span>
                <select
                  aria-label={webT("pulls.filter.review")}
                  value={filters.review}
                  onChange={(event) =>
                    onUpdateFilters({ review: event.target.value as PullRequestReviewFilter })
                  }
                  className="h-7 rounded-md border border-border bg-background px-2 text-xs text-foreground"
                >
                  {REVIEW_OPTIONS.map((option) => (
                    <option key={option.value} value={option.value}>
                      {webT(option.labelKey)}
                    </option>
                  ))}
                </select>
              </label>

              <label className="flex flex-col gap-1">
                <span className="font-medium text-muted-foreground">
                  {webT("pulls.filter.checks")}
                </span>
                <select
                  aria-label={webT("pulls.filter.checks")}
                  value={filters.checks}
                  onChange={(event) =>
                    onUpdateFilters({ checks: event.target.value as PullRequestChecksFilter })
                  }
                  className="h-7 rounded-md border border-border bg-background px-2 text-xs text-foreground"
                >
                  {CHECKS_OPTIONS.map((option) => (
                    <option key={option.value} value={option.value}>
                      {webT(option.labelKey)}
                    </option>
                  ))}
                </select>
              </label>

              {secondaryFilterActive ? (
                <Button
                  size="xs"
                  variant="ghost"
                  className="w-full"
                  onClick={() =>
                    onUpdateFilters({
                      projectId: "",
                      host: "",
                      author: "",
                      draft: "all",
                      review: "all",
                      checks: "all",
                    })
                  }
                >
                  {webT("pulls.resetFilters")}
                </Button>
              ) : null}
            </div>
          </PopoverPopup>
        </Popover>

        <Tooltip>
          <TooltipTrigger
            render={
              <Button
                size="icon-sm"
                variant="outline"
                aria-label={webT("pulls.refreshAria")}
                disabled={loading || !enabled}
                onClick={onRefresh}
              />
            }
          >
            <RefreshIcon size="sm" refreshing={loading} />
          </TooltipTrigger>
          <TooltipPopup side="bottom">{webT("pulls.refreshAria")}</TooltipPopup>
        </Tooltip>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2">
        <div
          className="flex flex-wrap items-center gap-1"
          role="tablist"
          aria-label={webT("pulls.stateFilterAria")}
        >
          {STATE_OPTIONS.map((option) => {
            const active = filters.state === option.value;
            return (
              <button
                key={option.value}
                type="button"
                role="tab"
                aria-selected={active}
                onClick={() => onUpdateFilters({ state: option.value })}
                className={cn(
                  "cursor-pointer rounded-md px-2.5 py-1 text-xs transition-colors",
                  active
                    ? "bg-accent font-medium text-foreground"
                    : "text-muted-foreground hover:bg-accent/50 hover:text-foreground",
                )}
              >
                {webT(option.labelKey)}
              </button>
            );
          })}
        </div>

        <div
          className="flex flex-wrap items-center gap-1"
          role="tablist"
          aria-label={webT("pulls.involvementFilterAria")}
        >
          {INVOLVEMENT_OPTIONS.map((option) => {
            const active = filters.involvement === option.value;
            return (
              <button
                key={option.value}
                type="button"
                role="tab"
                aria-selected={active}
                onClick={() => onUpdateFilters({ involvement: option.value })}
                className={cn(
                  "inline-flex cursor-pointer items-center gap-1.5 rounded-md px-2.5 py-1 text-xs transition-colors",
                  active
                    ? "bg-accent font-medium text-foreground"
                    : "text-muted-foreground hover:bg-accent/50 hover:text-foreground",
                )}
              >
                <option.Icon aria-hidden className="size-3.5" />
                <span>{webT(option.labelKey)}</span>
              </button>
            );
          })}
        </div>
      </div>
    </div>
  );
}
