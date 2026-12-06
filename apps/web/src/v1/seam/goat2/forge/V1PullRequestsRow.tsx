// PR row and loading skeleton for GOAT 2's full-screen Pull Requests route (`V1PullRequestsScreen`).
// Adapted from GOAT 1 `PullRequestRow.tsx`, `PullRequestListRow.tsx` and `PullRequestChecksPopover.tsx` (T3 Code / goat-si, MIT).
import { useState } from "react";
import type { PullRequestCheck, PullRequestChecksState } from "@goat2/contracts-rs";
import { ArrowUpRightIcon } from "../../../components/solar";
import { MiddleTruncate } from "../../../components/ui/middle-truncate";
import { Popover, PopoverPopup, PopoverTrigger } from "../../../components/ui/popover";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { cn } from "../../../lib/utils";
import { useWebT } from "../../../../i18n/index.ts";
import { safeHttpUrl } from "../safeHttpUrl.ts";
import {
  formatShortRelativeTime,
  pullRequestChecksStatePresentation,
  PullRequestChecksList,
  PullRequestConflictGlyph,
  PullRequestDiffStat,
  PullRequestReviewDecisionGlyph,
  PullRequestStateGlyph,
  summarizePullRequestChecks,
} from "./pullRequestPresentation.tsx";
import type { ListedPullRequest } from "./pullRequestsScreen.logic.ts";

type RowChecksLoad =
  | { readonly status: "idle" | "loading" }
  | { readonly status: "loaded"; readonly checks: ReadonlyArray<PullRequestCheck> }
  | { readonly status: "error"; readonly message: string };

/** CI icon that opens the PR's checks, fetched only when opened (v1 PullRequestChecksPopover.tsx:28-52, :131-196). */
function PullRequestRowChecks({
  entry,
  checksState,
  loadChecks,
}: {
  readonly entry: ListedPullRequest;
  readonly checksState: PullRequestChecksState;
  readonly loadChecks: (entry: ListedPullRequest) => Promise<ReadonlyArray<PullRequestCheck>>;
}) {
  const webT = useWebT();
  const presentation = pullRequestChecksStatePresentation(checksState);
  const [load, setLoad] = useState<RowChecksLoad>({ status: "idle" });
  const handleOpenChange = (open: boolean) => {
    if (!open || load.status === "loading") return;
    setLoad({ status: "loading" });
    loadChecks(entry).then(
      (checks) => setLoad({ status: "loaded", checks }),
      (error: unknown) =>
        setLoad({
          status: "error",
          message: error instanceof Error && error.message ? error.message : webT("threadPr.checksLoadError"),
        }),
    );
  };
  return (
    <Popover onOpenChange={handleOpenChange}>
      <PopoverTrigger
        nativeButton={false}
        aria-label={webT("pulls.checksAria", { status: presentation.label })}
        render={
          <span
            role="button"
            tabIndex={0}
            data-pulls-row-checks=""
            className="inline-flex shrink-0 cursor-pointer items-center rounded-sm focus-visible:outline-hidden focus-visible:ring-1 focus-visible:ring-ring"
          />
        }
        onClick={(event) => event.stopPropagation()}
        onKeyDown={(event) => event.stopPropagation()}
      >
        <presentation.Icon aria-hidden className={cn("size-3.5", presentation.toneClassName)} />
      </PopoverTrigger>
      <PopoverPopup align="start" width="md" side="bottom" data-pulls-row-checks-popover="">
        <p className="mb-2 font-medium text-sm">{presentation.label}</p>
        {load.status === "loaded" ? (
          <>
            {load.checks.length > 0 ? (
              <p className="mb-2 text-muted-foreground text-xs">{summarizePullRequestChecks(load.checks)}</p>
            ) : null}
            <PullRequestChecksList checks={load.checks} />
          </>
        ) : load.status === "error" ? (
          <p className="text-destructive text-xs">{load.message}</p>
        ) : (
          <p role="status" aria-label={webT("threadPr.loadingChecksAria")} className="text-muted-foreground text-xs">
            {webT("threadPr.loadingChecks")}
          </p>
        )}
      </PopoverPopup>
    </Popover>
  );
}

export function PullRequestListSkeleton() {
  const webT = useWebT();
  return (
    <div
      role="status"
      aria-label={webT("pulls.loadingAria")}
      data-pulls-loading=""
      className="space-y-1.5"
    >
      <span className="sr-only">{webT("pulls.loading")}</span>
      {[0, 1, 2, 3, 4, 5].map((index) => (
        <div
          key={index}
          aria-hidden="true"
          className="flex items-center gap-3 rounded-md px-3 py-2.5"
        >
          <span className="size-4 shrink-0 animate-pulse rounded-full bg-muted" />
          <div className="min-w-0 flex-1 space-y-1.5">
            <span className="block h-3.5 w-2/3 animate-pulse rounded bg-muted" />
            <span className="block h-2.5 w-1/2 animate-pulse rounded bg-muted" />
          </div>
          <span className="h-3 w-12 shrink-0 animate-pulse rounded bg-muted" />
        </div>
      ))}
    </div>
  );
}

export function V1PullRequestsRow({
  entry,
  selected,
  onSelect,
  loadChecks,
}: {
  readonly entry: ListedPullRequest;
  readonly selected: boolean;
  readonly onSelect: (entry: ListedPullRequest) => void;
  readonly loadChecks: (entry: ListedPullRequest) => Promise<ReadonlyArray<PullRequestCheck>>;
}) {
  const webT = useWebT();
  const { summary } = entry;
  const updated = formatShortRelativeTime(summary.updatedAt ?? summary.syncedAt);

  return (
    <div
      data-pulls-row={entry.key}
      className={cn(
        "group/pr-row flex items-center gap-1 rounded-md transition-colors",
        selected ? "bg-accent" : "hover:bg-accent/60",
      )}
    >
      <button
        type="button"
        data-pulls-row-select=""
        aria-current={selected ? "true" : undefined}
        onClick={() => onSelect(entry)}
        className="flex min-w-0 flex-1 cursor-pointer items-center gap-2.5 rounded-md px-3 py-2.5 text-left focus-visible:outline-hidden focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring"
      >
        <span className="relative mt-0.5 inline-flex w-4 shrink-0 self-start justify-center">
          <PullRequestStateGlyph state={summary.state} isDraft={summary.isDraft} />
          <span className="absolute -right-1 -bottom-1 inline-flex">
            <PullRequestConflictGlyph
              state={summary.state}
              isDraft={summary.isDraft}
              mergeability={summary.mergeability}
              baseBranch={summary.baseBranch}
              className="size-3 fill-background [stroke-width:2.5]"
            />
          </span>
        </span>

        <span className="min-w-0 flex-1">
          <span className="flex min-w-0 items-center gap-1.5">
            <span className="shrink-0 font-mono text-xs tabular-nums text-muted-foreground">
              #{summary.number}
            </span>
            <span className="min-w-0 truncate text-sm text-foreground">{summary.title}</span>
            <span className="flex shrink-0 items-center gap-1 text-2xs">
              {summary.checksState ? (
                <PullRequestRowChecks entry={entry} checksState={summary.checksState} loadChecks={loadChecks} />
              ) : null}
              {summary.reviewDecision ? (
                <PullRequestReviewDecisionGlyph decision={summary.reviewDecision} />
              ) : null}
            </span>
            {summary.additions !== undefined && summary.deletions !== undefined ? (
              <PullRequestDiffStat
                additions={summary.additions}
                deletions={summary.deletions}
                className="ml-auto"
              />
            ) : null}
          </span>

          <span className="mt-0.5 flex min-w-0 items-center gap-2 overflow-hidden text-2xs text-muted-foreground">
            {summary.author ? (
              <span className="shrink-0 truncate">@{summary.author.login}</span>
            ) : null}
            <span className="shrink-0 truncate">{summary.repository}</span>
            <span className="hidden min-w-0 items-center gap-1 font-mono sm:flex">
              <MiddleTruncate value={summary.headBranch} />
              <span className="shrink-0">→</span>
              <MiddleTruncate value={summary.baseBranch} className="max-w-[45%] shrink-0" />
            </span>
            {updated ? (
              <span className="ml-auto shrink-0 whitespace-nowrap tabular-nums">{updated}</span>
            ) : null}
          </span>
        </span>
      </button>

      {safeHttpUrl(summary.url) ? (
        <Tooltip>
          <TooltipTrigger
            render={
              <a
                href={safeHttpUrl(summary.url) ?? undefined}
                target="_blank"
                rel="noopener noreferrer"
                aria-label={webT("pulls.openExternalAria", { number: summary.number, host: summary.host })}
                className="mr-1.5 inline-flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground opacity-0 transition-opacity group-hover/pr-row:opacity-100 focus-visible:opacity-100 hover:bg-accent hover:text-foreground"
              />
            }
          >
            <ArrowUpRightIcon aria-hidden className="size-3.5" />
          </TooltipTrigger>
          <TooltipPopup>{webT("threadPr.openOnHost", { host: summary.host })}</TooltipPopup>
        </Tooltip>
      ) : null}
    </div>
  );
}
