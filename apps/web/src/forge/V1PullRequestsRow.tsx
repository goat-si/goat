// PR row and loading skeleton for GOAT 2's full-screen Pull Requests route (`V1PullRequestsScreen`).
import { useState } from "react";
import type { PullRequestCheck, PullRequestChecksState } from "@goat2/contracts-rs";
import { ArrowUpRightIcon, CheckIcon, LinkIcon } from "../components/solar";
import { MiddleTruncate } from "../components/ui/middle-truncate";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover";
import { toastManager } from "../components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { useCopyToClipboard } from "../hooks/useCopyToClipboard";
import { announce } from "../lib/announce";
import { cn } from "../lib/utils";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { safeHttpUrl } from "../safeHttpUrl.ts";
import { PullRequestActorAvatar, PullRequestLabelChip } from "./V1PullRequestDetailHeader.tsx";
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
import { pullRequestCardClickProps } from "./pullRequestExternalClick.ts";
import type {
  ListedPullRequest,
  PullRequestLabel,
  PullRequestRowDensity,
  PullRequestRowEnrichment,
} from "./pullRequestsScreen.logic.ts";

const MAX_ROW_LABELS = 3;

/** The height of one label chip: its snug text line plus its vertical padding. */
const ONE_LABEL_LINE_CLASS = "h-[calc(1lh+--spacing(1))] leading-snug";

type RowChecksLoad =
  | { readonly status: "idle" | "loading" }
  | { readonly status: "loaded"; readonly checks: ReadonlyArray<PullRequestCheck> }
  | { readonly status: "error"; readonly message: string };

/** CI icon that opens the PR's checks, fetched only when opened. */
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

function PullRequestRowLabels({
  labels,
  className,
}: {
  readonly labels: ReadonlyArray<PullRequestLabel>;
  readonly className?: string;
}) {
  if (labels.length === 0) return null;
  const visible = labels.slice(0, MAX_ROW_LABELS);
  const overflow = labels.length - visible.length;
  return (
    <span data-pulls-row-labels="" className={cn("inline-flex flex-wrap items-center gap-1", className)}>
      {visible.map((label) => (
        <PullRequestLabelChip key={label.name} label={label} />
      ))}
      {overflow > 0 ? (
        <span className="shrink-0 rounded-full bg-muted/60 px-1.5 py-0.5 font-mono text-[length:max(12px,0.75rem)] leading-none text-muted-foreground tabular-nums">
          +{overflow}
        </span>
      ) : null}
    </span>
  );
}

export function PullRequestListSkeleton() {
  const webT = useWebT();
  return (
    <div
      role="status"
      aria-label={webT("pulls.loadingAria")}
      data-pulls-loading=""
      className="motion-safe:animate-skeleton space-y-1.5"
    >
      <span className="sr-only">{webT("pulls.loading")}</span>
      {[0, 1, 2, 3, 4, 5].map((index) => (
        <div
          key={index}
          aria-hidden="true"
          className="flex items-center gap-3 rounded-lg border border-transparent px-3 py-2.5"
        >
          <span className="size-4 shrink-0 rounded-full bg-muted" />
          <div className="min-w-0 flex-1 space-y-1.5">
            <span className="block h-3.5 w-2/3 rounded-sm bg-muted" />
            <span className="block h-3 w-4/5 rounded-sm bg-muted/70" />
            <span className="block h-2.5 w-1/2 rounded-sm bg-muted" />
          </div>
          <span className="h-3 w-12 shrink-0 rounded-sm bg-muted" />
        </div>
      ))}
    </div>
  );
}

export function V1PullRequestsRow({
  entry,
  selected,
  density = "detailed",
  enrichment,
  onSelect,
  onIntent,
  loadChecks,
}: {
  readonly entry: ListedPullRequest;
  readonly selected: boolean;
  readonly density?: PullRequestRowDensity;
  readonly enrichment?: PullRequestRowEnrichment | undefined;
  readonly onSelect: (entry: ListedPullRequest) => void;
  readonly onIntent?: (entry: ListedPullRequest | null) => void;
  readonly loadChecks: (entry: ListedPullRequest) => Promise<ReadonlyArray<PullRequestCheck>>;
}) {
  const webT = useWebT();
  const { summary } = entry;
  const updated = formatShortRelativeTime(summary.updatedAt ?? summary.syncedAt, useWebLocale());
  const bodyExcerpt = enrichment?.bodyExcerpt ?? entry.bodyExcerpt;
  const labels = enrichment?.labels ?? entry.labels ?? [];
  const compactLabels = density === "compact" && labels.length > 0;
  const safeUrl = safeHttpUrl(summary.url);
  const authorDisplay = summary.author?.name?.trim() || (summary.author ? `@${summary.author.login}` : null);
  return (
    <div
      data-pulls-row={entry.key}
      data-pulls-row-density={density}
      className={cn(
        "group/pr-row relative flex items-stretch rounded-lg border border-transparent transition-[background-color] duration-[90ms] ease-out hover:duration-0",
        selected
          ? "bg-[var(--surface-row-selected,var(--accent))]"
          : "hover:bg-[var(--surface-row-hover,color-mix(in_srgb,var(--accent)_60%,transparent))]",
      )}
    >
      <button
        type="button"
        data-pulls-row-select=""
        aria-current={selected ? "true" : undefined}
        {...pullRequestCardClickProps(summary.url, () => onSelect(entry))}
        onPointerEnter={() => onIntent?.(entry)}
        onPointerLeave={(event) => {
          if (event.currentTarget !== document.activeElement) onIntent?.(null);
        }}
        onFocus={() => onIntent?.(entry)}
        onBlur={(event) => {
          if (!event.currentTarget.matches(":hover")) onIntent?.(null);
        }}
        className={cn(
          "flex min-w-0 flex-1 cursor-pointer items-start gap-2.5 rounded-lg px-3 text-left focus-visible:outline-hidden focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring",
          density === "detailed" ? "py-2.5" : "py-1.5",
        )}
      >
        <span className="relative mt-0.5 inline-flex w-4 shrink-0 justify-center">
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
            <span className="min-w-0 truncate text-sm font-semibold text-foreground">{summary.title}</span>
            <span className="flex shrink-0 items-center gap-1 text-[length:max(12px,0.75rem)]">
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
                className="ml-auto shrink-0"
              />
            ) : null}
          </span>

          {density === "detailed" && bodyExcerpt ? (
            <span
              data-pulls-row-excerpt=""
              className="mt-1 block min-w-0 truncate text-xs leading-snug text-muted-foreground"
            >
              {bodyExcerpt}
            </span>
          ) : null}

          <span
            className={cn(
              "flex min-w-0 items-center gap-2 overflow-hidden text-xs text-muted-foreground",
              density === "detailed" ? "mt-1.5" : "mt-0.5",
            )}
          >
            <span
              data-pulls-row-author=""
              className="inline-flex min-w-0 max-w-44 shrink-0 items-center gap-1.5"
            >
              <PullRequestActorAvatar actor={summary.author ?? null} className="size-5" />
              {authorDisplay ? (
                <span className="truncate font-medium text-foreground/85">{authorDisplay}</span>
              ) : null}
            </span>
            <span className="min-w-0 truncate text-muted-foreground/80">{summary.repository}</span>
            {/* One line high: what does not fit wraps below it and is clipped whole. The labels come first in flex order and
                the row runs in reverse, so the branch wraps before them yet still reads first. The empty, full-height item
                before the branch lets it wrap when it is alone; the labels use the same one before their first chip. */}
            <span
              className={cn(
                "-ml-2 flex min-w-0 flex-[1_1_0%] flex-row-reverse flex-wrap content-start items-center justify-end overflow-hidden before:order-1 before:h-full before:content-['']",
                compactLabels ? ONE_LABEL_LINE_CLASS : "h-4",
              )}
            >
              <span
                className={cn(
                  "order-2 min-w-0 max-w-max flex-[1_1_11rem] items-center gap-1 ps-2 font-mono text-[length:max(12px,0.75rem)] leading-4 text-muted-foreground/80",
                  density === "detailed" ? "hidden sm:flex" : "hidden @[620px]/pr-list:flex",
                )}
              >
                <MiddleTruncate value={summary.headBranch} />
                <span className="shrink-0">→</span>
                <MiddleTruncate value={summary.baseBranch} className="max-w-[45%] shrink-0" />
              </span>
              {compactLabels ? (
                <PullRequestRowLabels
                  labels={labels}
                  className={cn("min-w-0 content-start overflow-hidden ps-2 before:-mr-1 before:h-full before:content-['']", ONE_LABEL_LINE_CLASS)}
                />
              ) : null}
            </span>
            {updated ? (
              <span className="ml-auto shrink-0 whitespace-nowrap text-[length:max(12px,0.75rem)] tabular-nums">{updated}</span>
            ) : null}
          </span>

          {density === "detailed" && labels.length > 0 ? (
            <PullRequestRowLabels labels={labels} className="mt-1.5" />
          ) : null}
        </span>
      </button>

      {safeUrl ? (
        <div
          data-pulls-row-actions=""
          // Opaque pill, no backdrop-filter and no opacity transition: on macOS Chromium, adding and dropping a blur or
          // fade layer on every row hover re-rasterized the scroll tile under it and flashed rows blank white. The
          // toggle is instant. Not `invisible`, which would take the buttons out of keyboard focus.
          className="pointer-events-none absolute top-1.5 right-2 z-10 flex items-center gap-0.5 rounded-lg border border-border bg-popover p-0.5 opacity-0 shadow-xs group-hover/pr-row:pointer-events-auto group-hover/pr-row:opacity-100 focus-within:pointer-events-auto focus-within:opacity-100"
        >
          <CopyPullRequestLink key={safeUrl} url={safeUrl} number={summary.number} />
          <Tooltip>
            <TooltipTrigger
              render={
                <a
                  href={safeUrl}
                  target="_blank"
                  rel="noopener noreferrer"
                  aria-label={webT("pulls.openExternalAria", { number: summary.number, host: summary.host })}
                  className="inline-flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-hidden focus-visible:ring-1 focus-visible:ring-ring"
                />
              }
            >
              <ArrowUpRightIcon aria-hidden className="size-3.5" />
            </TooltipTrigger>
            <TooltipPopup>{webT("threadPr.openOnHost", { host: summary.host })}</TooltipPopup>
          </Tooltip>
        </div>
      ) : null}
    </div>
  );
}

function CopyPullRequestLink({ url, number }: { url: string; number: number }) {
  const webT = useWebT();
  const label = webT("pullRequest.referenceLink");
  const copiedLabel = webT("pullRequest.referenceCopied", { label });
  const { copyToClipboard: copyLink, isCopied } = useCopyToClipboard<HTMLButtonElement>({
    target: "pull request link",
    latestOnly: true,
    onCopy: (button) => {
      if (button.isConnected) announce(copiedLabel);
      else toastManager.add({ type: "success", title: copiedLabel });
    },
    onError: (error) =>
      toastManager.add({
        type: "error",
        title: webT("pullRequest.referenceCopyFailed", { label }),
        description: error.message,
      }),
  });

  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <button
            type="button"
            data-pulls-row-copy-link=""
            aria-label={isCopied ? copiedLabel : webT("pulls.copyLinkAria", { number })}
            onClick={(event) => {
              event.stopPropagation();
              copyLink(url, event.currentTarget);
            }}
            className="inline-flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-hidden focus-visible:ring-1 focus-visible:ring-ring"
          />
        }
      >
        {isCopied ? <CheckIcon aria-hidden className="size-3.5" /> : <LinkIcon aria-hidden className="size-3.5" />}
      </TooltipTrigger>
      <TooltipPopup>{isCopied ? copiedLabel : webT("pullRequest.copyLink")}</TooltipPopup>
    </Tooltip>
  );
}
