import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { localizeHostError } from "../i18n/hostErrors";
// GOAT 2 seam: thread header PR status chip (`#123` or `#123 · +2`) with single worst-state dot,
// multi-PR popover switcher, lazy checks loading, and live `subscribe_pull_request` updates.
// Strictly gated on host forge capability (`host_status.forge === true`).
import { useEffect, useRef, useState, useSyncExternalStore, type KeyboardEvent } from "react";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import type { PullRequestChecksState, PullRequestDetail, PullRequestSummary } from "@goat2/contracts-rs";
import { ArrowUpRightIcon, ChevronDownIcon, ExternalLinkIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { cn } from "../lib/utils";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { findThreadCard } from "../host/threadIdentity.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { V1Boundary } from "../V1Boundary";
import { usePullRequestLinking } from "../hooks/usePullRequestLinking.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { safeHttpUrl } from "../safeHttpUrl.ts";
import {
  pullRequestKey,
  resolveThreadCurrentBranch,
  resolveThreadPullRequests,
  summaryToRef,
  useForgePort,
} from "./forgePort.ts";
import { threadCardPullRequestStatus } from "./forgeThreadPullRequests.ts";
import {
  deriveChecksState,
  deriveWorstPullRequestStatus,
  PullRequestChecksList,
  summarizePullRequestChecks,
} from "./pullRequestPresentation.tsx";
import { V1ThreadPrRows } from "./V1ThreadPrRows.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { cardWatchesPullRequest, V1ThreadPrWatchButton } from "./V1ThreadPrWatchButton.tsx";
import { pullRequestCardClickProps, systemBrowserClickModifier } from "./pullRequestExternalClick.ts";

const CHECKS_STATE_LABEL_KEYS: Readonly<Partial<Record<PullRequestChecksState, WebTranslationKey>>> = {
  passing: "threadPr.checks.passingLabel",
  failing: "threadPr.checks.failingLabel",
  pending: "threadPr.checks.pendingLabel",
};

const subscribeNoHost = () => () => {};

const CHECKS_STATE_SHORT_KEYS: Readonly<Partial<Record<PullRequestChecksState, WebTranslationKey>>> = {
  passing: "threadPr.worst.checksPassed",
  failing: "threadPr.worst.checksFailed",
  pending: "threadPr.worst.checksPending",
};

function prStateLabelKey(summary: Pick<PullRequestSummary, "state" | "isDraft">): WebTranslationKey {
  if (summary.state === "merged") return "threadPr.state.merged";
  if (summary.state === "closed") return "threadPr.state.closed";
  if (summary.isDraft) return "threadPr.state.draft";
  return "threadPr.state.open";
}

export interface V1ThreadPrChipProps {
  readonly threadId: string;
  readonly cwd: string | null;
  readonly currentBranch?: string | null;
  readonly onOpenPullRequest: (summary: PullRequestSummary) => void;
  /** "rows": GOAT 1's details-card pull request rows (ThreadDetailsPrRows); "chip" (default): the compact chip. */
  readonly layout?: "chip" | "rows";
}

interface ChipPrEntry {
  readonly scope: string;
  readonly pullRequests: ReadonlyArray<PullRequestSummary>;
}

function replaceSummaryInList(
  list: ReadonlyArray<PullRequestSummary>,
  updated: PullRequestSummary,
): PullRequestSummary[] {
  const targetKey = pullRequestKey(summaryToRef(updated));
  let replaced = false;
  const next = list.map((item) => {
    if (pullRequestKey(summaryToRef(item)) === targetKey) {
      replaced = true;
      return updated;
    }
    return item;
  });
  return replaced ? next : [updated, ...next];
}

// Outside the component: React Compiler does not compile try/finally.
async function unlinkPullRequest(
  unlinking: boolean,
  setUnlinking: (unlinking: boolean) => void,
  linking: ReturnType<typeof usePullRequestLinking>,
  threadId: string,
  activeSummary: { readonly url: string },
  setPopoverOpen: (open: boolean) => void,
) {
  if (unlinking) return;
  setUnlinking(true);
  let done = false;
  try {
    done = await linking.changeLink(
      scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)),
      activeSummary.url,
      false,
    );
  } finally {
    setUnlinking(false);
  }
  if (done) setPopoverOpen(false);
}

export function V1ThreadPrChip({
  threadId,
  cwd,
  currentBranch: explicitCurrentBranch,
  onOpenPullRequest,
  layout = "chip",
}: V1ThreadPrChipProps) {
  const webT = useWebT();
  const client = useOptionalHostClient();
  const { port, enabled, listVersion } = useForgePort(client);
  const card = useSyncExternalStore(
    client ? cardsSubscribeOf(client) : subscribeNoHost,
    () => client ? findThreadCard(client.getSnapshot().state.cards, threadId) : undefined,
    () => undefined,
  );
  const currentScope = `${threadId}\u0000${cwd ?? ""}`;
  const workspaceBranch = explicitCurrentBranch ?? resolveThreadCurrentBranch(client, threadId);
  const [gitStatusBranch, setGitStatusBranch] = useState<{
    readonly scope: string;
    readonly branch: string | null;
  }>({ scope: currentScope, branch: null });
  const [prEntry, setPrEntry] = useState<ChipPrEntry>({ scope: currentScope, pullRequests: [] });
  const [selectedKeyEntry, setSelectedKeyEntry] = useState<{
    readonly scope: string;
    readonly key: string | null;
  }>({ scope: currentScope, key: null });
  const [popoverOpen, setPopoverOpen] = useState(false);
  const [detailsByKey, setDetailsByKey] = useState<Readonly<Record<string, PullRequestDetail>>>({});
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [unlinking, setUnlinking] = useState(false);
  // Bumped when a card change drops the loaded details, so an open popover reads its checks again.
  const [detailReload, setDetailReload] = useState(0);
  // Counts live pull_request_changed updates: a read that started before one must not overwrite it.
  const liveUpdates = useRef(0);
  const linking = usePullRequestLinking(GOAT2_ENVIRONMENT_ID);
  const scopeRef = useRef(currentScope);
  const cardPrRef = useRef(card?.pullRequests);
  const checksTriggerRef = useRef<HTMLButtonElement | null>(null);
  const switcherItemRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const scopeMatches = prEntry.scope === currentScope;
  const effectiveCurrentBranch =
    workspaceBranch ?? (gitStatusBranch.scope === currentScope ? gitStatusBranch.branch : null);
  const rawPullRequests = scopeMatches
    ? !popoverOpen && card
      ? resolveThreadPullRequests(threadCardPullRequestStatus(card.pullRequests))
      : prEntry.pullRequests
    : [];
  const linkedPullRequests =
    rawPullRequests.length > 0
      ? resolveThreadPullRequests(
          {
            pullRequest: rawPullRequests[0] ?? null,
            pullRequests: [...rawPullRequests],
          },
          effectiveCurrentBranch,
        )
      : [];
  const primarySummary = linkedPullRequests[0] ?? null;
  const requestedKey = selectedKeyEntry.scope === currentScope ? selectedKeyEntry.key : null;
  const inspectedSummary =
    (requestedKey
      ? linkedPullRequests.find((pr) => pullRequestKey(summaryToRef(pr)) === requestedKey)
      : undefined) ?? primarySummary;
  const activePopoverOpen = scopeMatches && popoverOpen;

  // ratchet-allow react-effect-hooks -- resets cross-thread PR state and fetches all linked PRs via thread_pull_request when forge is enabled
  useEffect(() => {
    if (scopeRef.current !== currentScope) {
      scopeRef.current = currentScope;
      setPrEntry({ scope: currentScope, pullRequests: [] });
      setGitStatusBranch({ scope: currentScope, branch: null });
      setSelectedKeyEntry({ scope: currentScope, key: null });
      setDetailsByKey({});
      setDetailError(null);
      setPopoverOpen(false);
    }
    if (!enabled) {
      setPrEntry({ scope: currentScope, pullRequests: [] });
      setDetailsByKey({});
      setDetailError(null);
      setPopoverOpen(false);
      return;
    }
    if (card) {
      if (cardPrRef.current !== card.pullRequests) {
        cardPrRef.current = card.pullRequests;
        setDetailsByKey({});
        setDetailReload((n) => n + 1);
      }
      const pullRequests = resolveThreadPullRequests(threadCardPullRequestStatus(card.pullRequests));
      setPrEntry({ scope: currentScope, pullRequests });
      return;
    }
    // A connected host may not have delivered the card yet. Wait for its card event.
    if (client) {
      setPrEntry({ scope: currentScope, pullRequests: [] });
      return;
    }
    let cancelled = false;
    const request = port.getThreadPullRequest({ threadId });
    void request
      .then((res) => {
        if (cancelled) return;
        const resolved = resolveThreadPullRequests(res, workspaceBranch);
        setPrEntry({ scope: currentScope, pullRequests: resolved });
        if (res.detail) {
          const detailKey = pullRequestKey(summaryToRef(res.detail.summary));
          const detail = res.detail;
          setDetailsByKey((prev) => ({ ...prev, [detailKey]: detail }));
        }
        if (resolved.length > 1 && workspaceBranch === null && cwd) {
          void port
            .getGitStatus({ cwd, threadId })
            .then((status) => {
              if (!cancelled && status.refName) {
                setGitStatusBranch({ scope: currentScope, branch: status.refName });
              }
            })
            .catch(() => {
              // Keep existing order when git_status is unavailable.
            });
        }
      })
      .catch(() => {
        if (!cancelled) {
          setPrEntry({ scope: currentScope, pullRequests: [] });
          setDetailsByKey({});
        }
      });
    return () => {
      cancelled = true;
    };
  }, [enabled, threadId, cwd, currentScope, listVersion, port, workspaceBranch, card, client]);

  const inspectedHost = inspectedSummary?.host ?? null;
  const inspectedRepo = inspectedSummary?.repository ?? null;
  const inspectedNumber = inspectedSummary?.number ?? null;

  // ratchet-allow react-effect-hooks -- subscribes to live pull_request_changed frames for the active PR
  useEffect(() => {
    if (!enabled || !activePopoverOpen || !cwd || !inspectedHost || !inspectedRepo || inspectedNumber === null) return;
    const reference = { host: inspectedHost, repository: inspectedRepo, number: inspectedNumber };
    const expectedKey = pullRequestKey(reference);
    return port.subscribePullRequest(
      { cwd, pullRequest: reference, threadId },
      (nextDetail) => {
        const incomingKey = pullRequestKey(summaryToRef(nextDetail.summary));
        if (incomingKey !== expectedKey) return;
        liveUpdates.current += 1;
        setPrEntry((prev) =>
          prev.scope === currentScope
            ? { scope: currentScope, pullRequests: replaceSummaryInList(prev.pullRequests, nextDetail.summary) }
            : prev,
        );
        setDetailsByKey((prev) => ({ ...prev, [incomingKey]: nextDetail }));
      },
    );
  }, [enabled, activePopoverOpen, cwd, threadId, currentScope, inspectedHost, inspectedRepo, inspectedNumber, port]);

  // ratchet-allow react-effect-hooks -- lazily loads PR checks via pull_request_get when popover opens or inspected PR switches
  useEffect(() => {
    if (!enabled || !activePopoverOpen || !cwd || !inspectedHost || !inspectedRepo || inspectedNumber === null) {
      return;
    }
    let cancelled = false;
    const reference = { host: inspectedHost, repository: inspectedRepo, number: inspectedNumber };
    const expectedKey = pullRequestKey(reference);
    setDetailLoading(true);
    setDetailError(null);
    const liveAtStart = liveUpdates.current;
    void port
      .getPullRequest({ cwd, pullRequest: reference, includeDetail: true, threadId })
      .then((loaded) => {
        // A live update that arrived meanwhile is newer than this read.
        if (cancelled || liveUpdates.current !== liveAtStart) return;
        const loadedKey = pullRequestKey(summaryToRef(loaded.summary));
        if (loadedKey !== expectedKey) return;
        setPrEntry((prev) =>
          prev.scope === currentScope
            ? { scope: currentScope, pullRequests: replaceSummaryInList(prev.pullRequests, loaded.summary) }
            : prev,
        );
        if (loaded.detail) {
          const loadedDetail = loaded.detail;
          setDetailsByKey((prev) => ({ ...prev, [loadedKey]: loadedDetail }));
        }
      })
      .catch((error: unknown) => {
        if (cancelled) return;
        setDetailError(error instanceof Error ? error.message : webT("threadPr.checksLoadError"));
      })
      .finally(() => {
        if (!cancelled) setDetailLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [enabled, activePopoverOpen, cwd, threadId, currentScope, inspectedHost, inspectedRepo, inspectedNumber, port, detailReload]);

  if (!enabled || !primarySummary || !inspectedSummary) return null;

  const extraCount = linkedPullRequests.length - 1;
  const displayDetails = activePopoverOpen ? detailsByKey : {};
  const worstStatus = deriveWorstPullRequestStatus(linkedPullRequests, displayDetails);
  const inspectedKey = pullRequestKey(summaryToRef(inspectedSummary));
  const matchingDetail = displayDetails[inspectedKey] ?? null;
  const activeSummary = matchingDetail?.summary ?? inspectedSummary;
  const primaryKey = pullRequestKey(summaryToRef(primarySummary));
  const primaryEffective = displayDetails[primaryKey]?.summary ?? primarySummary;
  const primaryStateLabel = webT(prStateLabelKey(primaryEffective));
  const activeChecksState =
    (matchingDetail?.checks ? deriveChecksState(matchingDetail.checks) : null) ??
    activeSummary.checksState ??
    null;
  const activeChecksLabelKey = activeChecksState
    ? CHECKS_STATE_LABEL_KEYS[activeChecksState]
    : undefined;
  const activeChecksLabel = webT(activeChecksLabelKey ?? "threadPr.checks.heading");
  const primaryChecksState =
    (displayDetails[primaryKey]?.checks ? deriveChecksState(displayDetails[primaryKey].checks) : null) ??
    primaryEffective.checksState ??
    null;
  const primaryChecksShortKey = primaryChecksState
    ? CHECKS_STATE_SHORT_KEYS[primaryChecksState]
    : undefined;
  const primaryChecksShortLabel = primaryChecksShortKey ? webT(primaryChecksShortKey) : null;

  const chipStatusText =
    extraCount > 0 ? worstStatus.label : (primaryChecksShortLabel ?? primaryStateLabel);
  const openChipAriaLabel =
    extraCount > 0
      ? webT("threadPr.chipOpenMultiAria", {
          number: primaryEffective.number,
          count: linkedPullRequests.length,
          status: worstStatus.label,
        })
      : webT("threadPr.chipOpenSingleAria", {
          number: primaryEffective.number,
          title: primaryEffective.title,
          status: worstStatus.label,
        });
  const checksTriggerAriaLabel =
    extraCount > 0
      ? webT("threadPr.chipChecksMultiAria", {
          number: primaryEffective.number,
          extra: extraCount,
          count: linkedPullRequests.length,
          status: worstStatus.label,
        })
      : primaryChecksShortLabel
        ? webT("threadPr.chipChecksSingleAria", {
            number: primaryEffective.number,
            status: primaryChecksShortLabel,
          })
        : webT("threadPr.chipChecksFallbackAria", {
            number: primaryEffective.number,
            status: worstStatus.label,
          });

  const inspectedIndex = Math.max(
    0,
    linkedPullRequests.findIndex((pr) => pullRequestKey(summaryToRef(pr)) === inspectedKey),
  );

  const openPickedPullRequest = (pr: PullRequestSummary) => {
    const pickedKey = pullRequestKey(summaryToRef(pr));
    setSelectedKeyEntry({ scope: currentScope, key: pickedKey });
    setPopoverOpen(false);
    onOpenPullRequest(displayDetails[pickedKey]?.summary ?? pr);
  };

  // v1 ThreadPullRequestsPanel.tsx "Unlink from thread" (@916b5ccc1b2): unlink the PR the popover shows.
  const unlinkActive = () => unlinkPullRequest(unlinking, setUnlinking, linking, threadId, activeSummary, setPopoverOpen);

  const focusSwitcherAt = (index: number) => {
    const target = linkedPullRequests[index];
    if (!target) return;
    setSelectedKeyEntry({ scope: currentScope, key: pullRequestKey(summaryToRef(target)) });
    switcherItemRefs.current[index]?.focus();
  };

  const handleSwitcherKeyDown = (event: KeyboardEvent<HTMLElement>, currentIndex: number) => {
    const count = linkedPullRequests.length;
    if (count === 0 || isImeComposingEvent(event)) return;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      focusSwitcherAt((currentIndex + 1) % count);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      focusSwitcherAt((currentIndex - 1 + count) % count);
    } else if (event.key === "Home") {
      event.preventDefault();
      focusSwitcherAt(0);
    } else if (event.key === "End") {
      event.preventDefault();
      focusSwitcherAt(count - 1);
    } else if (event.key === "Enter") {
      event.preventDefault();
      const target = linkedPullRequests[currentIndex];
      if (target) openPickedPullRequest(target);
    } else if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      setPopoverOpen(false);
      checksTriggerRef.current?.focus();
    }
  };

  const popoverNode = (
        <Popover
          open={activePopoverOpen}
          onOpenChange={(nextOpen) => {
            // Rows: the chevron sits on the current pull request's line, so it always opens on that pull request.
            if (nextOpen && layout === "rows") setSelectedKeyEntry({ scope: currentScope, key: primaryKey });
            setPopoverOpen(nextOpen);
          }}
        >
          <PopoverTrigger
            render={
              <button
                ref={checksTriggerRef}
                type="button"
                data-thread-pr-checks-trigger=""
                aria-label={checksTriggerAriaLabel}
                className="inline-flex h-6 cursor-pointer items-center gap-1 px-2 transition-colors hover:bg-accent/60 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
              />
            }
          >
            {layout === "rows" ? null : (
              <span className="hidden sm:inline whitespace-nowrap text-muted-foreground">
                {chipStatusText}
              </span>
            )}
            <ChevronDownIcon aria-hidden className="size-3 text-muted-foreground" />
          </PopoverTrigger>
          <PopoverPopup
            align="end"
            width="md"
            side="bottom"
            data-thread-pr-popover=""
            onKeyDown={(event) => {
              if (event.key === "Escape") {
                event.preventDefault();
                event.stopPropagation();
                setPopoverOpen(false);
                checksTriggerRef.current?.focus();
              } else if (
                linkedPullRequests.length > 1 &&
                (event.key === "ArrowDown" || event.key === "ArrowUp" || event.key === "Home" || event.key === "End") &&
                !(event.target instanceof HTMLElement && event.target.hasAttribute("data-thread-pr-switcher-item"))
              ) {
                handleSwitcherKeyDown(event, inspectedIndex);
              }
            }}
          >
            <div className="space-y-3">
              {linkedPullRequests.length > 1 ? (
                <div
                  data-thread-pr-switcher=""
                  className="space-y-1 border-b border-border/60 pb-2"
                >
                  <p className="font-medium text-xs uppercase tracking-wide text-muted-foreground">
                    {webT("threadPr.linkedHeading", { count: linkedPullRequests.length })}
                  </p>
                  <div
                    role="listbox"
                    aria-label={webT("threadPr.switcherAria")}
                    className="space-y-0.5"
                  >
                    {linkedPullRequests.map((pr, index) => {
                      const itemKey = pullRequestKey(summaryToRef(pr));
                      const isSelected = itemKey === inspectedKey;
                      const itemStatus = deriveWorstPullRequestStatus([pr], detailsByKey);
                      const isCurrentBranch =
                        effectiveCurrentBranch !== null && pr.headBranch === effectiveCurrentBranch;
                      return (
                        <button
                          key={itemKey}
                          ref={(node) => {
                            switcherItemRefs.current[index] = node;
                          }}
                          type="button"
                          role="option"
                          aria-selected={isSelected}
                          tabIndex={isSelected ? 0 : -1}
                          data-thread-pr-switcher-item={String(pr.number)}
                          aria-label={`${webT("threadPr.openDetailsAria", { number: pr.number })}: ${pr.title}`}
                          onMouseEnter={() =>
                            setSelectedKeyEntry({ scope: currentScope, key: itemKey })
                          }
                          onFocus={() =>
                            setSelectedKeyEntry({ scope: currentScope, key: itemKey })
                          }
                          onKeyDown={(event) => handleSwitcherKeyDown(event, index)}
                          {...pullRequestCardClickProps(pr.url, () => openPickedPullRequest(pr), () => setPopoverOpen(false))}
                          className={cn(
                            "flex w-full min-w-0 cursor-pointer items-center gap-1.5 rounded-md px-2 py-1.5 text-left text-xs transition-colors focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring",
                            isSelected ? "bg-accent/70" : "hover:bg-accent/40",
                          )}
                        >
                          <span
                            aria-hidden="true"
                            className={cn("size-2 shrink-0 rounded-full", itemStatus.dotClassName)}
                          />
                          <span className="shrink-0 font-mono tabular-nums font-medium">
                            #{pr.number}
                          </span>
                          <span className="min-w-0 flex-1 truncate text-foreground">
                            {pr.title}
                          </span>
                          {isCurrentBranch ? (
                            <span className="shrink-0 text-xs text-muted-foreground">
                              {webT("threadPr.currentBranch")}
                            </span>
                          ) : null}
                          <ArrowUpRightIcon aria-hidden className="size-3 shrink-0 text-muted-foreground" />
                        </button>
                      );
                    })}
                  </div>
                </div>
              ) : null}

              <div className="flex items-start justify-between gap-2">
                <div className="min-w-0">
                  <p className="truncate font-medium text-sm">
                    #{activeSummary.number} {activeSummary.title}
                  </p>
                  <p className="truncate font-mono text-xs text-muted-foreground">
                    {activeSummary.headBranch} → {activeSummary.baseBranch}
                  </p>
                </div>
                {safeHttpUrl(activeSummary.url) ? (
                  <a
                    href={safeHttpUrl(activeSummary.url) ?? undefined}
                    target="_blank"
                    rel="noopener noreferrer"
                    aria-label={webT("threadPr.openInBrowserAria", { number: activeSummary.number })}
                    className="inline-flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
                  >
                    <ExternalLinkIcon aria-hidden className="size-3.5" />
                  </a>
                ) : null}
              </div>

              <div className="space-y-1.5 border-t border-border/60 pt-2">
                <p className="font-medium text-xs">{activeChecksLabel}</p>
                {matchingDetail?.checks ? (
                  <p className="text-muted-foreground text-xs">
                    {summarizePullRequestChecks(matchingDetail.checks)}
                  </p>
                ) : null}
                {detailLoading && !matchingDetail ? (
                  <div
                    role="status"
                    aria-label={webT("threadPr.loadingChecksAria")}
                    data-pr-checks-skeleton=""
                    className="motion-safe:animate-skeleton space-y-1.5 py-0.5"
                  >
                    <span className="sr-only">{webT("threadPr.loadingChecks")}</span>
                    <div className="flex items-center gap-2">
                      <span aria-hidden="true" className="size-3.5 shrink-0 rounded-full bg-muted" />
                      <span aria-hidden="true" className="h-3 flex-1 rounded-sm bg-muted" />
                    </div>
                    <div className="flex items-center gap-2">
                      <span aria-hidden="true" className="size-3.5 shrink-0 rounded-full bg-muted" />
                      <span aria-hidden="true" className="h-3 w-3/4 rounded-sm bg-muted" />
                    </div>
                  </div>
                ) : detailError ? (
                  <p className="text-destructive text-xs">{localizeHostError(detailError)}</p>
                ) : matchingDetail?.checks ? (
                  <PullRequestChecksList checks={matchingDetail.checks} />
                ) : (
                  <p className="text-muted-foreground text-xs">{webT("threadPr.noChecks")}</p>
                )}
              </div>

              {activeSummary.mergeability === "conflicting" ? (
                <p className="rounded-md bg-destructive/10 px-2 py-1.5 text-xs text-destructive">
                  {webT("threadPr.conflictsNotice", { baseBranch: activeSummary.baseBranch })}
                </p>
              ) : null}

              <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 pt-2">
                {safeHttpUrl(activeSummary.url) ? (
                  <a
                    href={safeHttpUrl(activeSummary.url) ?? undefined}
                    target="_blank"
                    rel="noopener noreferrer"
                    data-pr-open-external=""
                    className="inline-flex h-6 items-center gap-1 rounded-md border border-border/70 px-2 text-xs text-foreground transition-colors hover:bg-accent/60 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <ExternalLinkIcon aria-hidden className="size-3" />
                    <span>{webT("threadPr.openOnHost", { host: activeSummary.host })}</span>
                  </a>
                ) : null}
                <div className="flex flex-wrap items-center justify-end gap-1.5">
                  <V1ThreadPrWatchButton
                    client={client}
                    threadId={threadId}
                    summary={activeSummary}
                    watching={cardWatchesPullRequest(card?.pullRequests, activeSummary)}
                  />
                  <Button
                    size="xs"
                    variant="ghost"
                    data-thread-pr-unlink=""
                    disabled={unlinking}
                    onClick={() => void unlinkActive()}
                  >
                    {webT("threadPr.unlink")}
                  </Button>
                  <Button
                    size="xs"
                    variant="outline"
                    onClick={() => {
                      setPopoverOpen(false);
                      onOpenPullRequest(activeSummary);
                    }}
                  >
                    {webT("threadPr.details")}
                  </Button>
                </div>
              </div>
            </div>
          </PopoverPopup>
        </Popover>
  );

  if (layout === "rows") {
    return (
      <V1ThreadPrRows
        pullRequests={linkedPullRequests.map((pr) => displayDetails[pullRequestKey(summaryToRef(pr))]?.summary ?? pr)}
        detailsByKey={displayDetails}
        onOpenPullRequest={onOpenPullRequest}
        moreControl={popoverNode}
      />
    );
  }

  return (
    <V1Boundary style={{ display: "inline-flex", alignItems: "center", flexShrink: 0 }}>
      <div
        data-thread-pr-chip=""
        data-thread-pr-count={String(linkedPullRequests.length)}
        className="inline-flex shrink-0 items-center overflow-hidden rounded-full border border-border/70 bg-muted/40 text-xs text-foreground"
      >
        <Tooltip>
          <TooltipTrigger
            render={
              <button
                type="button"
                data-thread-pr-chip-open=""
                aria-label={openChipAriaLabel}
                {...pullRequestCardClickProps(primaryEffective.url, () => onOpenPullRequest(primaryEffective))}
                className="inline-flex h-6 cursor-pointer items-center gap-1.5 px-2 transition-colors hover:bg-accent/60 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
              />
            }
          >
            <span
              aria-hidden="true"
              data-thread-pr-worst-dot={worstStatus.tone}
              className={cn("size-2 shrink-0 rounded-full", worstStatus.dotClassName)}
            />
            <span className="font-mono tabular-nums font-medium">#{primaryEffective.number}</span>
            {extraCount > 0 ? (
              <span
                data-thread-pr-extra-count={String(extraCount)}
                className="font-mono tabular-nums text-muted-foreground"
              >
                · +{extraCount}
              </span>
            ) : null}
          </TooltipTrigger>
          <TooltipPopup side="bottom">
            <span className="block">
              {extraCount > 0
                ? webT("threadPr.chipTooltipMulti", {
                    number: primaryEffective.number,
                    extra: extraCount,
                    status: worstStatus.label,
                  })
                : webT("threadPr.chipTooltipSingle", {
                    number: primaryEffective.number,
                    title: primaryEffective.title,
                  })}
            </span>
            <span data-pr-system-browser-hint="" className="block text-muted-foreground">
              {webT("threadPr.systemBrowserClickHint", { modifier: systemBrowserClickModifier() })}
            </span>
          </TooltipPopup>
        </Tooltip>

        <span aria-hidden className="h-3.5 w-px bg-border/70" />

        {popoverNode}
      </div>
    </V1Boundary>
  );
}
