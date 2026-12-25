import { localizeHostError } from "../i18n/hostErrors";
// GOAT 2 seam: Right panel `Pull Requests` tab (`surface.kind === "pull-requests"`).
// Bound 1:1 to `@goat2/contracts-rs` `thread_pull_request` (`ThreadPullRequestStatus`).
// Fetches only while `visible` and host forge capability is advertised (`host_status.forge === true`),
// honoring TTL caches with a one-shot explicit refresh flag. A moved host pull request refresh epoch (C-4) drops the
// port's caches and moves `version`, so the tab reads again on a host push with no polling.
import { useEffect, useRef, useState } from "react";
import type { PullRequestState, PullRequestSummary } from "@goat2/contracts-rs";
import { ArrowUpRightIcon, RefreshCwIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { MiddleTruncate } from "../components/ui/middle-truncate";
import { ScrollArea } from "../components/ui/scroll-area";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { cn } from "../lib/utils";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebLocale, useWebT, webT as translate, type WebTranslationKey } from "../i18n/index.ts";
import { safeHttpUrl } from "../safeHttpUrl.ts";
import {
  pullRequestKey,
  resolveThreadCurrentBranch,
  resolveThreadPullRequests,
  summaryToRef,
  useForgePort,
} from "./forgePort.ts";
import {
  formatShortRelativeTime,
  pullRequestChecksStatePresentation,
  PullRequestConflictGlyph,
  PullRequestDiffStat,
  PullRequestReviewDecisionGlyph,
  PullRequestStateGlyph,
} from "./pullRequestPresentation.tsx";
import { pullRequestCardClickProps } from "./pullRequestExternalClick.ts";

export interface V1PullRequestsSurfaceProps {
  readonly threadId: string | null;
  readonly cwd: string | null;
  readonly visible: boolean;
  readonly onSelectPullRequest: (summary: PullRequestSummary) => void;
}

type StateFilter = PullRequestState | "all";

const STATE_FILTERS: ReadonlyArray<{ readonly id: StateFilter; readonly labelKey: WebTranslationKey }> = [
  { id: "open", labelKey: "threadPr.state.open" },
  { id: "merged", labelKey: "threadPr.state.merged" },
  { id: "closed", labelKey: "threadPr.state.closed" },
  { id: "all", labelKey: "threadPr.state.all" },
];

function PullRequestRow({
  pr,
  onSelect,
}: {
  readonly pr: PullRequestSummary;
  readonly onSelect: (summary: PullRequestSummary) => void;
}) {
  const t = useWebT();
  const checksPresentation = pr.checksState ? pullRequestChecksStatePresentation(pr.checksState) : null;
  const updated = formatShortRelativeTime(pr.updatedAt ?? pr.syncedAt, useWebLocale());
  const safePrUrl = safeHttpUrl(pr.url);
  return (
    <div
      data-pr-list-row={pr.number}
      className="group/pr-row flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-accent/60"
    >
      <span className="relative inline-flex w-4 shrink-0 justify-center">
        <PullRequestStateGlyph state={pr.state} isDraft={pr.isDraft} />
        <span className="absolute -right-1 -bottom-1 inline-flex">
          <PullRequestConflictGlyph
            state={pr.state}
            isDraft={pr.isDraft}
            mergeability={pr.mergeability}
            baseBranch={pr.baseBranch}
            className="size-3"
          />
        </span>
      </span>

      <button
        type="button"
        {...pullRequestCardClickProps(pr.url, () => onSelect(pr))}
        className="flex min-w-0 flex-1 cursor-pointer flex-col text-left focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring rounded-sm"
      >
        <span className="flex min-w-0 items-center gap-1.5">
          <span className="shrink-0 font-mono text-xs tabular-nums text-muted-foreground">
            #{pr.number}
          </span>
          <span className="min-w-0 truncate text-sm font-semibold text-foreground">{pr.title}</span>
          <span className="flex shrink-0 items-center gap-1 text-[length:max(12px,0.75rem)]">
            {checksPresentation ? (
              <Tooltip>
                <TooltipTrigger render={<span className="inline-flex shrink-0" />}>
                  <checksPresentation.Icon
                    role="img"
                    aria-label={checksPresentation.label}
                    className={cn("size-3.5", checksPresentation.toneClassName)}
                  />
                </TooltipTrigger>
                <TooltipPopup>{checksPresentation.label}</TooltipPopup>
              </Tooltip>
            ) : null}
            {pr.reviewDecision ? (
              <PullRequestReviewDecisionGlyph decision={pr.reviewDecision} />
            ) : null}
          </span>
          {pr.additions !== undefined && pr.deletions !== undefined ? (
            <PullRequestDiffStat
              additions={pr.additions}
              deletions={pr.deletions}
              className="ml-auto"
            />
          ) : null}
        </span>

        <span className="flex min-w-0 items-center gap-1.5 overflow-hidden text-[length:max(12px,0.75rem)] text-muted-foreground">
          {pr.author ? <span className="shrink-0 truncate">@{pr.author.login}</span> : null}
          <span className="flex min-w-0 items-center gap-1 font-mono">
            <MiddleTruncate value={pr.headBranch} />
            <span className="shrink-0">→</span>
            <MiddleTruncate value={pr.baseBranch} className="max-w-[45%] shrink-0" />
          </span>
          {updated ? (
            <span className="ml-auto shrink-0 whitespace-nowrap tabular-nums">{updated}</span>
          ) : null}
        </span>
      </button>

      {safePrUrl ? (
        <Tooltip>
          <TooltipTrigger
            render={
              <a
                href={safePrUrl}
                target="_blank"
                rel="noopener noreferrer"
                aria-label={t("pulls.openExternalAria", { number: pr.number, host: pr.host })}
                className="inline-flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground opacity-0 transition-opacity group-hover/pr-row:opacity-100 focus-visible:opacity-100 hover:bg-accent hover:text-foreground"
              />
            }
          >
            <ArrowUpRightIcon aria-hidden className="size-3.5" />
          </TooltipTrigger>
          <TooltipPopup>{t("threadPr.openOnHost", { host: pr.host })}</TooltipPopup>
        </Tooltip>
      ) : null}
    </div>
  );
}

function matchesSearch(pr: PullRequestSummary, query: string): boolean {
  const needle = query.trim().toLowerCase();
  if (!needle) return true;
  return (
    `#${pr.number}`.includes(needle) ||
    String(pr.number).includes(needle) ||
    pr.title.toLowerCase().includes(needle) ||
    pr.headBranch.toLowerCase().includes(needle) ||
    pr.baseBranch.toLowerCase().includes(needle) ||
    (pr.author?.login.toLowerCase().includes(needle) ?? false)
  );
}

export function V1PullRequestsSurface({
  threadId,
  cwd,
  visible,
  onSelectPullRequest,
}: V1PullRequestsSurfaceProps) {
  const webT = useWebT();
  const client = useOptionalHostClient();
  const { port, enabled, reconnecting, version } = useForgePort(client);
  const currentScope = `${threadId ?? ""}\u0000${cwd ?? ""}`;
  const [stateFilter, setStateFilter] = useState<StateFilter>("open");
  const [query, setQuery] = useState("");
  const [threadPrEntry, setThreadPrEntry] = useState<{
    readonly scope: string;
    readonly prs: ReadonlyArray<PullRequestSummary>;
    readonly error: string | null;
  }>({ scope: currentScope, prs: [], error: null });
  const [loading, setLoading] = useState(false);
  const [refreshTick, setRefreshTick] = useState(0);
  const lastForcedRefreshRef = useRef(0);
  const scopeRef = useRef(currentScope);
  const scopeMatches = threadPrEntry.scope === currentScope;
  const linkedPrs = scopeMatches ? threadPrEntry.prs : [];
  const error = scopeMatches ? threadPrEntry.error : null;
  const currentBranch = resolveThreadCurrentBranch(client, threadId);

  // ratchet-allow react-effect-hooks -- loads all thread-linked pull requests via thread_pull_request only while tab is visible and forge capability is active
  useEffect(() => {
    const forceRefresh = refreshTick !== lastForcedRefreshRef.current;
    lastForcedRefreshRef.current = refreshTick;
    if (scopeRef.current !== currentScope) {
      scopeRef.current = currentScope;
      setThreadPrEntry({ scope: currentScope, prs: [], error: null });
    }
    if (!enabled || !visible) {
      setLoading(false);
      return;
    }
    if (!threadId) {
      setThreadPrEntry({ scope: currentScope, prs: [], error: null });
      setLoading(false);
      return;
    }
    let cancelled = false;
    setLoading(true);
    setThreadPrEntry((prev) =>
      prev.scope === currentScope ? { ...prev, error: null } : { scope: currentScope, prs: [], error: null },
    );
    void port
      .getThreadPullRequest({
        threadId,
        ...(forceRefresh ? { refresh: true } : {}),
      })
      .then((res) => {
        if (cancelled) return;
        setThreadPrEntry({
          scope: currentScope,
          prs: resolveThreadPullRequests(res, currentBranch),
          error: null,
        });
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        setThreadPrEntry({
          scope: currentScope,
          prs: [],
          error: err instanceof Error ? err.message : translate("pullRequest.loadFailed"),
        });
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [enabled, visible, threadId, cwd, currentScope, currentBranch, version, refreshTick, port]);

  const filteredThreadPrs = linkedPrs.filter(
    (pr) => (stateFilter === "all" || pr.state === stateFilter) && matchesSearch(pr, query),
  );

  return (
    <div inert={reconnecting || undefined} data-right-panel="pull-requests" className="flex min-h-0 flex-1 flex-col bg-background text-foreground">
      <div className="shrink-0 border-b border-border/60 px-2 py-1.5">
        <h3 className="sr-only">{webT("nav.pullRequests")}</h3>
        <div className="flex flex-wrap items-center gap-1.5">
          <div className="flex flex-wrap items-center gap-1" role="tablist" aria-label={webT("pullRequest.stateFilter")}>
            {STATE_FILTERS.map((filter) => {
              const active = stateFilter === filter.id;
              return (
                <button
                  key={filter.id}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  onClick={() => setStateFilter(filter.id)}
                  className={cn(
                    "cursor-pointer rounded-md px-2 py-1 text-[length:max(12px,0.75rem)] transition-colors duration-[90ms] ease-out hover:duration-0",
                    active
                      ? "bg-accent font-semibold text-foreground"
                      : "text-muted-foreground hover:bg-accent/50 hover:text-foreground",
                  )}
                >
                  {webT(filter.labelKey)}
                </button>
              );
            })}
          </div>
          <div className="min-w-0 flex-1 basis-44">
            <Input
              aria-label={webT("pulls.filtersAria")}
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder={webT("pulls.filtersAria")}
              aria-description={webT("pullRequest.filterHint")}
              size="sm"
            />
          </div>
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  size="icon-xs"
                  variant="ghost"
                  aria-label={webT("pulls.refreshAria")}
                  disabled={loading}
                  onClick={() => setRefreshTick((tick) => tick + 1)}
                />
              }
            >
              <RefreshCwIcon aria-hidden className={cn("size-3.5", loading && "motion-safe:animate-spin")} />
            </TooltipTrigger>
            <TooltipPopup side="bottom">{webT("pulls.refreshAria")}</TooltipPopup>
          </Tooltip>
        </div>
      </div>

      <ScrollArea className="min-h-0 flex-1">
        <div className="space-y-3 p-2">
          {error ? (
            <div className="flex flex-col items-center gap-2 px-4 py-8 text-center">
              <p className="text-destructive text-xs">{localizeHostError(error)}</p>
              <Button size="xs" variant="outline" onClick={() => setRefreshTick((tick) => tick + 1)}>
                {webT("status.action.retry")}
              </Button>
            </div>
          ) : loading && filteredThreadPrs.length === 0 ? (
            <div
              role="status"
              aria-label={webT("pulls.loadingAria")}
              data-pr-list-skeleton=""
              className="motion-safe:animate-skeleton space-y-2 px-2 py-2"
            >
              <span className="sr-only">{webT("pulls.loading")}</span>
              {[0, 1, 2].map((index) => (
                <div key={index} className="flex items-center gap-2 rounded-md py-1.5">
                  <span aria-hidden="true" className="size-4 shrink-0 rounded-full bg-muted" />
                  <div className="min-w-0 flex-1 space-y-1">
                    <span aria-hidden="true" className="block h-3.5 w-3/4 rounded-sm bg-muted" />
                    <span aria-hidden="true" className="block h-2.5 w-1/2 rounded-sm bg-muted" />
                  </div>
                </div>
              ))}
            </div>
          ) : filteredThreadPrs.length === 0 ? (
            <p className="px-2 py-8 text-center text-muted-foreground text-xs">
              {linkedPrs.length === 0
                ? webT("pullRequest.noLinked")
                : webT("pullRequest.noLinkedMatches")}
            </p>
          ) : (
            <section aria-label={webT("pullRequest.linkedToThread")} className="space-y-1">
              <p className="px-2 font-semibold text-[length:max(12px,0.75rem)] uppercase tracking-wide text-muted-foreground">
                {webT("pullRequest.linkedToThread")}
              </p>
              {filteredThreadPrs.map((pr) => (
                <PullRequestRow
                  key={pullRequestKey(summaryToRef(pr))}
                  pr={pr}
                  onSelect={onSelectPullRequest}
                />
              ))}
            </section>
          )}
          <p
            data-pr-list-scope-note=""
            className="border-t border-border/50 px-2 pt-2 text-[length:max(12px,0.75rem)] text-muted-foreground"
          >
            {webT("pullRequest.showingLinked")}
          </p>
        </div>
      </ScrollArea>
    </div>
  );
}
