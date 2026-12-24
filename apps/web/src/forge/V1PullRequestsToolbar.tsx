// Toolbar for GOAT 2's full-screen Pull Requests route (`V1PullRequestsScreen`).
// Adapted from GOAT 1 `PullRequestsColumn.tsx` and `PullRequestListFilters.tsx` (T3 Code / goat-si, MIT).
import { useId, type ReactNode, type RefObject } from "react";
import type { PullRequestInvolvement, PullRequestListState } from "@goat2/contracts-rs";
import {
  ListFilterIcon,
  SearchIcon,
  XIcon,
} from "../components/solar";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { Textarea } from "../components/ui/textarea";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover";
import { RefreshIcon } from "../components/ui/refresh-icon";
import {
  Select,
  SelectItem,
  SelectPopup,
  SelectTrigger,
  SelectValue,
} from "../components/ui/select";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { PullRequestsViewMenu } from "./PullRequestsViewMenu.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import {
  hasSecondaryFilters,
  labelFilterValues,
  type PullRequestChecksFilter,
  type PullRequestDraftFilter,
  type PullRequestReviewFilter,
  type PullRequestScreenFilters,
  type WorkspacePullRequestProject,
} from "./pullRequestsScreen.logic.ts";
import type { PullRequestListScope } from "./pullRequestSearch.logic.ts";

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
}> = [
  { value: "all", labelKey: "pulls.involvement.all" },
  { value: "reviewing", labelKey: "pulls.involvement.reviewing" },
  { value: "authored", labelKey: "pulls.involvement.authored" },
  { value: "assigned", labelKey: "pulls.involvement.assigned" },
  { value: "mentions", labelKey: "pulls.involvement.mentions" },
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

const ALL_FILTER_SENTINEL = "__all__";

/**
 * Text of the top-row controls that leaves the screen (kept for screen readers) when the list column is narrower
 * than 48rem, e.g. beside an open detail pane, so the row stays one line.
 */
export const COMPACT_LABEL_CLASS = "@max-3xl/pr-list:sr-only";

interface ToolbarFilterOption {
  readonly value: string;
  readonly label: string;
}

function ToolbarFilterSelect({
  ariaLabel,
  label,
  value,
  options,
  onChange,
}: {
  readonly ariaLabel: string;
  readonly label: string;
  readonly value: string;
  readonly options: ReadonlyArray<ToolbarFilterOption>;
  readonly onChange: (value: string) => void;
}) {
  const effectiveValue = value === "" ? ALL_FILTER_SENTINEL : value;
  const selectedLabel =
    options.find((option) => option.value === effectiveValue)?.label ?? options[0]?.label ?? "";
  return (
    <div className="flex flex-col gap-1">
      <span className="font-medium text-muted-foreground">{label}</span>
      <Select
        value={effectiveValue}
        onValueChange={(next) => {
          if (next === null) return;
          const raw = String(next);
          onChange(raw === ALL_FILTER_SENTINEL ? "" : raw);
        }}
      >
        <SelectTrigger
          size="sm"
          aria-label={ariaLabel}
          className="w-full min-w-0 text-xs font-normal"
        >
          <SelectValue>{selectedLabel}</SelectValue>
        </SelectTrigger>
        <SelectPopup align="start" alignItemWithTrigger={false}>
          {options.map((option) => (
            <SelectItem key={option.value} value={option.value} className="text-xs sm:text-xs">
              {option.label}
            </SelectItem>
          ))}
        </SelectPopup>
      </Select>
    </div>
  );
}

export interface V1PullRequestsToolbarProps {
  readonly filters: PullRequestScreenFilters;
  readonly supportsListInvolvement?: boolean;
  readonly workspaceProjects: ReadonlyArray<WorkspacePullRequestProject>;
  readonly availableHosts: ReadonlyArray<string>;
  readonly availableAuthors: ReadonlyArray<string>;
  readonly loading: boolean;
  readonly enabled: boolean;
  readonly searchInputRef: RefObject<HTMLInputElement | null>;
  readonly hideSearch?: boolean | undefined;
  readonly onUpdateFilters: (patch: Partial<PullRequestScreenFilters>) => void;
  readonly onSubmitQuery: (query: string) => void;
  readonly onRefresh: () => void;
  /** Present when the host can search across repositories (lane L5). */
  readonly scope?: PullRequestListScope | undefined;
  readonly onScopeChange?: ((scope: PullRequestListScope) => void) | undefined;
  /** Leads the top row (the Pull requests | Issues switch). */
  readonly leading?: ReactNode;
  /** Extra actions placed just before Refresh at the end of the top row (New issue). */
  readonly trailing?: ReactNode;
}

export function V1PullRequestsToolbar({
  filters,
  supportsListInvolvement = false,
  workspaceProjects,
  availableHosts,
  availableAuthors,
  loading,
  enabled,
  searchInputRef,
  hideSearch = false,
  onUpdateFilters,
  onSubmitQuery,
  onRefresh,
  scope,
  onScopeChange,
  leading,
  trailing,
}: V1PullRequestsToolbarProps) {
  const webT = useWebT();
  const labelHintId = useId();
  const secondaryFilterActive = hasSecondaryFilters(filters);
  const involvementOptions = INVOLVEMENT_OPTIONS.filter(
    (option) =>
      (option.value !== "assigned" && option.value !== "mentions") || (supportsListInvolvement && scope !== "github"),
  );
  const authorChoices =
    filters.author && !availableAuthors.some((login) => login.toLowerCase() === filters.author.toLowerCase())
      ? [filters.author, ...availableAuthors]
      : availableAuthors;

  return (
    <div data-pulls-toolbar="" className="flex flex-col gap-3">
      <div data-pulls-toolbar-top="" className="flex min-h-7 flex-wrap items-center gap-2">
        {leading}
        {!hideSearch ? (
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
                if (isImeComposingEvent(event)) return;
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
                className="absolute top-1/2 right-1.5 inline-flex size-5 -translate-y-1/2 cursor-pointer items-center justify-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground"
              >
                <XIcon aria-hidden className="size-3" />
              </button>
            ) : null}
          </div>
        ) : null}

        <div className="ml-auto flex flex-wrap items-center justify-end gap-2">
          <PullRequestsViewMenu
            filters={filters}
            scope={scope}
            labelClassName={COMPACT_LABEL_CLASS}
            onScopeChange={onScopeChange}
            onUpdateFilters={onUpdateFilters}
          />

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
              <span className={COMPACT_LABEL_CLASS}>{webT("pulls.filters")}</span>
            </PopoverTrigger>
            <PopoverPopup align="end" className="w-72 p-3">
              <div className="space-y-3 text-xs">
                {workspaceProjects.length > 1 ? (
                  <ToolbarFilterSelect
                    ariaLabel={webT("pulls.filter.project")}
                    label={webT("pulls.filter.project")}
                    value={filters.projectId}
                    onChange={(projectId) => onUpdateFilters({ projectId })}
                    options={[
                      { value: ALL_FILTER_SENTINEL, label: webT("pulls.filter.allProjects") },
                      ...workspaceProjects.map((project) => ({
                        value: project.id,
                        label: project.title,
                      })),
                    ]}
                  />
                ) : null}

                {availableHosts.length > 1 ? (
                  <ToolbarFilterSelect
                    ariaLabel={webT("pulls.filter.host")}
                    label={webT("pulls.filter.host")}
                    value={filters.host}
                    onChange={(host) => onUpdateFilters({ host })}
                    options={[
                      { value: ALL_FILTER_SENTINEL, label: webT("pulls.filter.allHosts") },
                      ...availableHosts.map((host) => ({ value: host, label: host })),
                    ]}
                  />
                ) : null}

                {authorChoices.length > 0 ? (
                  <ToolbarFilterSelect
                    ariaLabel={webT("pulls.filter.author")}
                    label={webT("pulls.filter.author")}
                    value={filters.author}
                    onChange={(author) => onUpdateFilters({ author })}
                    options={[
                      { value: ALL_FILTER_SENTINEL, label: webT("pulls.filter.allAuthors") },
                      ...authorChoices.map((login) => ({ value: login, label: `@${login}` })),
                    ]}
                  />
                ) : null}

                <ToolbarFilterSelect
                  ariaLabel={webT("pulls.filter.draft")}
                  label={webT("pulls.filter.draft")}
                  value={filters.draft}
                  onChange={(draft) => onUpdateFilters({ draft: draft as PullRequestDraftFilter })}
                  options={DRAFT_OPTIONS.map((option) => ({
                    value: option.value,
                    label: webT(option.labelKey),
                  }))}
                />

                <ToolbarFilterSelect
                  ariaLabel={webT("pulls.filter.review")}
                  label={webT("pulls.filter.review")}
                  value={filters.review}
                  onChange={(review) =>
                    onUpdateFilters({ review: review as PullRequestReviewFilter })
                  }
                  options={REVIEW_OPTIONS.map((option) => ({
                    value: option.value,
                    label: webT(option.labelKey),
                  }))}
                />

                <ToolbarFilterSelect
                  ariaLabel={webT("pulls.filter.checks")}
                  label={webT("pulls.filter.checks")}
                  value={filters.checks}
                  onChange={(checks) =>
                    onUpdateFilters({ checks: checks as PullRequestChecksFilter })
                  }
                  options={CHECKS_OPTIONS.map((option) => ({
                    value: option.value,
                    label: webT(option.labelKey),
                  }))}
                />

                <label className="grid gap-1">
                  <span>{webT("pulls.filter.label")}</span>
                  <Textarea aria-label={webT("pulls.filter.label")} aria-describedby={labelHintId} aria-invalid={labelFilterValues(filters.label) === null} value={filters.label} maxLength={1009} onChange={(event) => onUpdateFilters({ label: event.target.value })} />
                  <span id={labelHintId}>{webT(labelFilterValues(filters.label) === null ? "pulls.filter.labelInvalid" : "pulls.filter.labelHint")}</span>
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
                        label: "",
                      })
                    }
                  >
                    {webT("pulls.resetFilters")}
                  </Button>
                ) : null}
              </div>
            </PopoverPopup>
          </Popover>

          {trailing}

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
      </div>

      <div data-pulls-toolbar-filters="" className="flex min-h-7 flex-wrap items-center justify-between gap-2">
        {/* From 56rem both groups fit on one row in every language. Narrower, as beside an open detail pane, this one is
            a select. The wrapper hides it because the shared segmented class outranks utilities. */}
        <div className="@max-4xl/pr-list:hidden">
          <div className="goat2-segmented" role="tablist" aria-label={webT("pulls.involvementFilterAria")}>
            {involvementOptions.map((option) => (
              <button
                key={option.value}
                type="button"
                role="tab"
                aria-selected={filters.involvement === option.value}
                onClick={() => onUpdateFilters({ involvement: option.value })}
                className="goat2-segment"
              >
                {webT(option.labelKey)}
              </button>
            ))}
          </div>
        </div>
        <Select
          value={filters.involvement}
          onValueChange={(next) => {
            if (next !== null) onUpdateFilters({ involvement: next as PullRequestInvolvement });
          }}
        >
          <SelectTrigger
            size="sm"
            aria-label={webT("pulls.involvementFilterAria")}
            className="hidden w-auto max-w-fit min-w-20 flex-[1_1_5rem] text-xs font-medium @max-4xl/pr-list:inline-flex"
          >
            <SelectValue>
              {webT(
                INVOLVEMENT_OPTIONS.find((option) => option.value === filters.involvement)?.labelKey ??
                  "pulls.involvement.all",
              )}
            </SelectValue>
          </SelectTrigger>
          <SelectPopup align="start" alignItemWithTrigger={false}>
            {involvementOptions.map((option) => (
              <SelectItem key={option.value} value={option.value} className="text-xs sm:text-xs">
                {webT(option.labelKey)}
              </SelectItem>
            ))}
          </SelectPopup>
        </Select>

        <div className="goat2-segmented ml-auto" role="tablist" aria-label={webT("pulls.stateFilterAria")}>
          {STATE_OPTIONS.map((option) => (
            <button
              key={option.value}
              type="button"
              role="tab"
              aria-selected={filters.state === option.value}
              onClick={() => onUpdateFilters({ state: option.value })}
              className="goat2-segment"
            >
              {webT(option.labelKey)}
            </button>
          ))}
        </div>
      </div>
    </div>
  );
}
