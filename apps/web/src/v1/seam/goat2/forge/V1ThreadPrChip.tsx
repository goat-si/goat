// GOAT 2 seam: thread header PR status chip with lazy checks popover and live
// `subscribe_pull_request` / `pull_request_changed` updates.
// Strictly gated on host forge capability (`host_status.forge === true`).
import { useEffect, useRef, useState } from "react";
import type { PullRequestDetail, PullRequestSummary } from "@goat2/contracts-rs";
import { ChevronDownIcon, ExternalLinkIcon } from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { Popover, PopoverPopup, PopoverTrigger } from "../../../components/ui/popover";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { cn } from "../../../lib/utils";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { V1Boundary } from "../../V1Boundary";
import { pullRequestKey, summaryToRef, useForgePort } from "./forgePort.ts";
import {
  deriveChecksState,
  PullRequestChecksList,
  pullRequestChecksStatePresentation,
  PullRequestConflictGlyph,
  PullRequestReviewDecisionGlyph,
  resolvePrStatePresentation,
  summarizePullRequestChecks,
} from "./pullRequestPresentation.tsx";

export interface V1ThreadPrChipProps {
  readonly threadId: string;
  readonly cwd: string | null;
  readonly onOpenPullRequest: (summary: PullRequestSummary) => void;
}

export function V1ThreadPrChip({ threadId, cwd, onOpenPullRequest }: V1ThreadPrChipProps) {
  const client = useOptionalHostClient();
  const { port, enabled, version } = useForgePort(client);
  const currentScope = `${threadId}\u0000${cwd ?? ""}`;
  const [summaryEntry, setSummaryEntry] = useState<{
    readonly scope: string;
    readonly summary: PullRequestSummary | null;
  }>({ scope: currentScope, summary: null });
  const [popoverOpen, setPopoverOpen] = useState(false);
  const [detail, setDetail] = useState<PullRequestDetail | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const scopeRef = useRef(currentScope);
  const scopeMatches = summaryEntry.scope === currentScope;
  const summary = scopeMatches ? summaryEntry.summary : null;
  const activePopoverOpen = scopeMatches && popoverOpen;

  // ratchet-allow react-effect-hooks -- resets cross-thread PR state and fetches linked PR summary via thread_pull_request when forge is enabled
  useEffect(() => {
    if (scopeRef.current !== currentScope) {
      scopeRef.current = currentScope;
      setSummaryEntry({ scope: currentScope, summary: null });
      setDetail(null);
      setDetailError(null);
      setPopoverOpen(false);
    }
    if (!enabled) {
      setSummaryEntry({ scope: currentScope, summary: null });
      setDetail(null);
      setDetailError(null);
      setPopoverOpen(false);
      return;
    }
    let cancelled = false;
    void port
      .getThreadPullRequest({ threadId })
      .then((res) => {
        if (cancelled) return;
        const nextSummary = res.pullRequest;
        setSummaryEntry({ scope: currentScope, summary: nextSummary });
        if (
          res.detail &&
          nextSummary &&
          pullRequestKey(summaryToRef(res.detail.summary)) === pullRequestKey(summaryToRef(nextSummary))
        ) {
          setDetail(res.detail);
        } else {
          setDetail((prev) =>
            prev && nextSummary && pullRequestKey(summaryToRef(prev.summary)) === pullRequestKey(summaryToRef(nextSummary))
              ? prev
              : null,
          );
        }
      })
      .catch(() => {
        if (!cancelled) {
          setSummaryEntry({ scope: currentScope, summary: null });
          setDetail(null);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [enabled, threadId, cwd, currentScope, version, port]);

  const summaryHost = summary?.host ?? null;
  const summaryRepo = summary?.repository ?? null;
  const summaryNumber = summary?.number ?? null;

  // ratchet-allow react-effect-hooks -- subscribes to live pull_request_changed frames while a linked PR is shown in the header
  useEffect(() => {
    if (!enabled || !cwd || !summaryHost || !summaryRepo || summaryNumber === null) return;
    const reference = { host: summaryHost, repository: summaryRepo, number: summaryNumber };
    const expectedKey = pullRequestKey(reference);
    return port.subscribePullRequest(
      { cwd, pullRequest: reference, threadId },
      (nextDetail) => {
        if (pullRequestKey(summaryToRef(nextDetail.summary)) !== expectedKey) return;
        setSummaryEntry({ scope: currentScope, summary: nextDetail.summary });
        setDetail(nextDetail);
      },
    );
  }, [enabled, cwd, threadId, currentScope, summaryHost, summaryRepo, summaryNumber, port]);

  // ratchet-allow react-effect-hooks -- lazily loads PR checks via pull_request_get when checks popover opens (v1 PullRequestChecksPopover.tsx:30-54)
  useEffect(() => {
    if (!enabled || !activePopoverOpen || !cwd || !summaryHost || !summaryRepo || summaryNumber === null) {
      return;
    }
    let cancelled = false;
    const reference = { host: summaryHost, repository: summaryRepo, number: summaryNumber };
    const expectedKey = pullRequestKey(reference);
    setDetailLoading(true);
    setDetailError(null);
    void port
      .getPullRequest({ cwd, pullRequest: reference, includeDetail: true })
      .then((loaded) => {
        if (cancelled) return;
        if (pullRequestKey(summaryToRef(loaded.summary)) !== expectedKey) return;
        setSummaryEntry({ scope: currentScope, summary: loaded.summary });
        if (loaded.detail) setDetail(loaded.detail);
      })
      .catch((error: unknown) => {
        if (cancelled) return;
        setDetailError(error instanceof Error ? error.message : "Unable to load PR checks.");
      })
      .finally(() => {
        if (!cancelled) setDetailLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [enabled, activePopoverOpen, cwd, currentScope, summaryHost, summaryRepo, summaryNumber, port]);

  if (!enabled || !summary) return null;

  const summaryKey = pullRequestKey(summaryToRef(summary));
  const matchingDetail =
    detail !== null && pullRequestKey(summaryToRef(detail.summary)) === summaryKey ? detail : null;
  const activeSummary = matchingDetail?.summary ?? summary;
  const statePresentation = resolvePrStatePresentation({
    state: activeSummary.state,
    isDraft: activeSummary.isDraft,
  });
  const effectiveChecksState =
    (matchingDetail?.checks ? deriveChecksState(matchingDetail.checks) : null) ??
    activeSummary.checksState ??
    null;
  const checksPresentation = effectiveChecksState
    ? pullRequestChecksStatePresentation(effectiveChecksState)
    : null;

  return (
    <V1Boundary style={{ display: "inline-flex", alignItems: "center", flexShrink: 0 }}>
      <div
        data-thread-pr-chip=""
        className="inline-flex shrink-0 items-center overflow-hidden rounded-full border border-border/70 bg-muted/40 text-xs text-foreground"
      >
        <Tooltip>
          <TooltipTrigger
            render={
              <button
                type="button"
                data-thread-pr-chip-open=""
                onClick={() => onOpenPullRequest(activeSummary)}
                className="inline-flex h-6 cursor-pointer items-center gap-1.5 px-2 transition-colors hover:bg-accent/60 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
              />
            }
          >
            <statePresentation.Icon
              aria-hidden
              className={cn("size-3.5 shrink-0", statePresentation.toneClassName)}
            />
            <span className="font-mono tabular-nums font-medium">#{activeSummary.number}</span>
            {activeSummary.reviewDecision ? (
              <PullRequestReviewDecisionGlyph decision={activeSummary.reviewDecision} />
            ) : null}
            <PullRequestConflictGlyph
              state={activeSummary.state}
              isDraft={activeSummary.isDraft}
              mergeability={activeSummary.mergeability}
              baseBranch={activeSummary.baseBranch}
            />
          </TooltipTrigger>
          <TooltipPopup side="bottom">
            Open PR #{activeSummary.number}: {activeSummary.title}
          </TooltipPopup>
        </Tooltip>

        <span aria-hidden className="h-3.5 w-px bg-border/70" />

        <Popover open={activePopoverOpen} onOpenChange={setPopoverOpen}>
          <PopoverTrigger
            render={
              <button
                type="button"
                data-thread-pr-checks-trigger=""
                aria-label={
                  checksPresentation
                    ? `PR #${activeSummary.number} ${checksPresentation.shortLabel}`
                    : `PR #${activeSummary.number} status and checks`
                }
                className="inline-flex h-6 cursor-pointer items-center gap-1 px-2 transition-colors hover:bg-accent/60 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
              />
            }
          >
            {checksPresentation ? (
              <>
                <checksPresentation.Icon
                  aria-hidden
                  className={cn("size-3.5 shrink-0", checksPresentation.toneClassName)}
                />
                <span className="hidden sm:inline whitespace-nowrap text-muted-foreground">
                  {checksPresentation.shortLabel}
                </span>
              </>
            ) : (
              <span className="whitespace-nowrap text-muted-foreground">
                {statePresentation.label}
              </span>
            )}
            <ChevronDownIcon aria-hidden className="size-3 text-muted-foreground" />
          </PopoverTrigger>
          <PopoverPopup align="end" width="md" side="bottom" data-thread-pr-popover="">
            <div className="space-y-3">
              <div className="flex items-start justify-between gap-2">
                <div className="min-w-0">
                  <p className="truncate font-medium text-sm">
                    #{activeSummary.number} {activeSummary.title}
                  </p>
                  <p className="truncate font-mono text-2xs text-muted-foreground">
                    {activeSummary.headBranch} → {activeSummary.baseBranch}
                  </p>
                </div>
                <a
                  href={activeSummary.url}
                  target="_blank"
                  rel="noopener noreferrer"
                  aria-label={`Open PR #${activeSummary.number} in browser`}
                  className="inline-flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
                >
                  <ExternalLinkIcon aria-hidden className="size-3.5" />
                </a>
              </div>

              <div className="space-y-1.5 border-t border-border/60 pt-2">
                <p className="font-medium text-xs">
                  {checksPresentation?.label ?? "Checks"}
                </p>
                {matchingDetail?.checks ? (
                  <p className="text-muted-foreground text-xs">
                    {summarizePullRequestChecks(matchingDetail.checks)}
                  </p>
                ) : null}
                {detailLoading && !matchingDetail ? (
                  <div
                    role="status"
                    aria-label="Loading checks"
                    data-pr-checks-skeleton=""
                    className="space-y-1.5 py-0.5"
                  >
                    <span className="sr-only">Loading checks…</span>
                    <div className="flex items-center gap-2">
                      <span aria-hidden="true" className="size-3.5 shrink-0 animate-pulse rounded-full bg-muted" />
                      <span aria-hidden="true" className="h-3 flex-1 animate-pulse rounded bg-muted" />
                    </div>
                    <div className="flex items-center gap-2">
                      <span aria-hidden="true" className="size-3.5 shrink-0 animate-pulse rounded-full bg-muted" />
                      <span aria-hidden="true" className="h-3 w-3/4 animate-pulse rounded bg-muted" />
                    </div>
                  </div>
                ) : detailError ? (
                  <p className="text-destructive text-xs">{detailError}</p>
                ) : matchingDetail?.checks ? (
                  <PullRequestChecksList checks={matchingDetail.checks} />
                ) : (
                  <p className="text-muted-foreground text-xs">No checks reported</p>
                )}
              </div>

              {activeSummary.mergeability === "conflicting" ? (
                <p className="rounded-md bg-destructive/10 px-2 py-1.5 text-xs text-destructive">
                  Conflicts with {activeSummary.baseBranch}. Resolve conflicts before merging.
                </p>
              ) : null}

              <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 pt-2">
                <a
                  href={activeSummary.url}
                  target="_blank"
                  rel="noopener noreferrer"
                  data-pr-open-external=""
                  className="inline-flex h-6 items-center gap-1 rounded-md border border-border/70 px-2 text-xs text-foreground transition-colors hover:bg-accent/60 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <ExternalLinkIcon aria-hidden className="size-3" />
                  <span>Open on {activeSummary.host}</span>
                </a>
                <Button
                  size="xs"
                  variant="outline"
                  onClick={() => {
                    setPopoverOpen(false);
                    onOpenPullRequest(activeSummary);
                  }}
                >
                  Details
                </Button>
              </div>
            </div>
          </PopoverPopup>
        </Popover>
      </div>
    </V1Boundary>
  );
}
