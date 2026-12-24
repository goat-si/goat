// Shared search footer rows for Verdicts 95 (capped results) and 97 (partial/total cross-host failure).
// Rendered strictly OUTSIDE role="listbox" in both Command Palette and Thread Sidebar.
import { useEffect, useId, useRef, useState } from "react";
import { useWebT } from "../i18n/index.ts";
import type {
  PaletteThreadSearchProgress,
  PaletteUnavailableSearchHost,
} from "./search.ts";

const LIVE_ANNOUNCE_DELAY_MS = 500;

export interface SearchStatusFooterProps {
  /** Number of visible search result rows currently displayed. */
  readonly visibleCount: number;
  /** True while the main query is still in flight (suppresses live announcements until settled). */
  readonly isPending: boolean;
  /** Verdict 95: server reported more matches beyond the current cap. */
  readonly hasMore: boolean;
  /** Verdict 97: remote machines that could not answer (offline or timed out). */
  readonly unavailableHosts: ReadonlyArray<PaletteUnavailableSearchHost>;
  /** Verdict 97: zero hosts answered at all (renders role="alert"). */
  readonly allHostsFailed: boolean;
  /** Non-reachability search error (e.g. host error while connected); renders GOAT 1 wording + Retry. */
  readonly searchFailed?: boolean | undefined;
  /** Optional partial indexing progress while the search index is still building. */
  readonly indexProgress?: PaletteThreadSearchProgress | null | undefined;
  /** True while retrying failed peers; keeps Retry button aria-disabled="true" with Retrying… label. */
  readonly retryingHosts: boolean;
  /** Re-queries ONLY the failed peers without shifting existing results or highlight. */
  readonly onRetryFailedPeers: () => void;
  /** Re-runs the full search when zero hosts answered. */
  readonly onRetryAll: () => void;
  /** Compact spacing variant for narrow sidebar lists. */
  readonly compact?: boolean | undefined;
}

export function formatUnavailableSummary(
  t: ReturnType<typeof useWebT>,
  hosts: ReadonlyArray<PaletteUnavailableSearchHost>,
): string {
  const first = hosts[0]?.name ?? "";
  const second = hosts[1]?.name ?? "";
  if (hosts.length === 1) {
    return t("search.partialUnavailableOne", { a: first });
  }
  if (hosts.length === 2) {
    return t("search.partialUnavailableTwo", { a: first, b: second });
  }
  return t("search.partialUnavailableMany", { a: first, b: second, count: hosts.length - 2 });
}

function unavailableSignature(hosts: ReadonlyArray<PaletteUnavailableSearchHost>): string {
  return hosts.map((h) => `${h.host}:${h.reason}`).join("|");
}

function NeutralOutlineInfoIcon() {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.4"
      className="size-3.5 shrink-0 text-muted-foreground"
    >
      <circle cx="8" cy="8" r="6.25" />
      <path d="M8 7.2v3.6" strokeLinecap="round" />
      <circle cx="8" cy="4.9" r="0.65" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function SearchStatusFooter(props: SearchStatusFooterProps) {
  const {
    visibleCount,
    isPending,
    hasMore,
    unavailableHosts,
    allHostsFailed,
    searchFailed = false,
    indexProgress = null,
    retryingHosts,
    onRetryFailedPeers,
    onRetryAll,
    compact = false,
  } = props;
  const t = useWebT();
  const popoverId = useId();
  const [popoverOpen, setPopoverOpen] = useState(false);
  const [liveMessage, setLiveMessage] = useState("");
  const lastAnnouncedRef = useRef<{ readonly capped: boolean; readonly unavailSig: string }>({
    capped: false,
    unavailSig: "",
  });

  const showAllFailed = !isPending && allHostsFailed;
  const showSearchFailed = !isPending && !allHostsFailed && searchFailed;
  const showPartial = !isPending && !allHostsFailed && !searchFailed && unavailableHosts.length > 0;
  const showIndexing =
    !isPending &&
    !allHostsFailed &&
    !searchFailed &&
    indexProgress !== null &&
    indexProgress.total > 0 &&
    indexProgress.indexed < indexProgress.total;
  const showCapped = !isPending && !allHostsFailed && !searchFailed && hasMore && visibleCount > 0;
  const showPopover = showPartial && popoverOpen;

  // Verdict 95 & 97: single polite role="status" (aria-atomic="true"), ~500 ms after results settle,
  // announcing ONLY when the capped state or unreachable host set changes.
  const currentUnavailSig = showPartial ? unavailableSignature(unavailableHosts) : "";
  const cappedText = showCapped ? t("search.resultsCapped", { count: visibleCount }) : "";
  const partialText = showPartial ? formatUnavailableSummary(t, unavailableHosts) : "";

  // ratchet-allow react-effect-hooks -- schedules Verdict 95/97 500ms polite live-region announcement timer after settle
  useEffect(() => {
    if (isPending || retryingHosts || showAllFailed || showSearchFailed) return;
    const prev = lastAnnouncedRef.current;
    const cappedChanged = prev.capped !== showCapped;
    const unavailChanged = prev.unavailSig !== currentUnavailSig;
    if (!cappedChanged && !unavailChanged) return;

    const timer = setTimeout(() => {
      const parts: string[] = [];
      if (unavailChanged && showPartial && partialText) {
        parts.push(partialText);
      }
      if (cappedChanged && showCapped && cappedText) {
        parts.push(cappedText);
      }
      lastAnnouncedRef.current = { capped: showCapped, unavailSig: currentUnavailSig };
      setLiveMessage(parts.join(" "));
    }, LIVE_ANNOUNCE_DELAY_MS);

    return () => {
      clearTimeout(timer);
    };
  }, [isPending, retryingHosts, showAllFailed, showSearchFailed, showCapped, showPartial, currentUnavailSig, partialText, cappedText]);

  const hasVisibleRows = showAllFailed || showSearchFailed || showPartial || showIndexing || showCapped;
  const pxClass = compact ? "px-2" : "px-3";

  return (
    <div
      data-goat2-search-status-footer=""
      className={hasVisibleRows ? "flex shrink-0 flex-col border-t border-border/50" : undefined}
    >
      {/* Verdict 97: Zero hosts answered -> role="alert" with Retry; ordinary host search error -> polite role="status" (GOAT 1) with Retry. */}
      {showAllFailed || showSearchFailed ? (
        <div
          role={showAllFailed ? "alert" : undefined}
          data-testid={showAllFailed ? "search-all-hosts-failed" : "search-messages-failed"}
          className={`flex items-center justify-between gap-2 ${pxClass} py-2 text-[12px] leading-4 text-muted-foreground`}
        >
          <span className="flex min-w-0 items-center gap-1.5">
            <NeutralOutlineInfoIcon />
            <span role={showAllFailed ? undefined : "status"} className="truncate">
              {showAllFailed ? t("search.allHostsFailed") : t("search.messagesFailed")}
            </span>
          </span>
          <button
            type="button"
            data-testid="search-retry-button"
            aria-disabled={retryingHosts ? "true" : undefined}
            className="shrink-0 cursor-pointer rounded-[calc(var(--radius-mark)+1px)] px-1.5 py-0.5 text-[12px] font-medium text-foreground/80 underline-offset-2 hover:bg-accent hover:text-foreground focus-visible:outline-1 focus-visible:outline-ring aria-disabled:cursor-default aria-disabled:opacity-60"
            onClick={() => {
              if (retryingHosts) return;
              onRetryAll();
            }}
          >
            {retryingHosts ? t("search.retrying") : t("search.retry")}
          </button>
        </div>
      ) : null}

      {/* Verdict 97: Partial failure row pinned ABOVE verdict-95 cap row (neutral outline icon, no amber/red fill). */}
      {showPartial ? (
        <div
          data-testid="search-partial-failure-row"
          className={`relative flex flex-col gap-1 ${pxClass} py-1.5 text-[12px] leading-4 text-muted-foreground`}
        >
          {visibleCount === 0 ? (
            <div data-testid="search-partial-empty" className="text-[12px] text-muted-foreground">
              {t("search.partialEmpty")}
            </div>
          ) : null}
          <div className="flex items-center justify-between gap-2">
            <span className="flex min-w-0 items-center gap-1.5">
              <NeutralOutlineInfoIcon />
              <button
                type="button"
                data-testid="search-unavailable-details-trigger"
                aria-expanded={showPopover}
                aria-controls={popoverId}
                aria-label={t("search.unreachableDetailsLabel")}
                className="min-w-0 cursor-pointer truncate text-left text-[12px] text-muted-foreground hover:text-foreground focus-visible:outline-1 focus-visible:outline-ring"
                onClick={() => setPopoverOpen((open) => !open)}
              >
                {partialText}
              </button>
            </span>
            <button
              type="button"
              data-testid="search-retry-button"
              aria-disabled={retryingHosts ? "true" : undefined}
              className="shrink-0 cursor-pointer rounded-[calc(var(--radius-mark)+1px)] px-1.5 py-0.5 text-[12px] font-medium text-foreground/80 underline-offset-2 hover:bg-accent hover:text-foreground focus-visible:outline-1 focus-visible:outline-ring aria-disabled:cursor-default aria-disabled:opacity-60"
              onClick={() => {
                if (retryingHosts) return;
                onRetryFailedPeers();
              }}
            >
              {retryingHosts ? t("search.retrying") : t("search.retry")}
            </button>
          </div>
          {showPopover ? (
            <div
              id={popoverId}
              data-testid="search-unavailable-popover"
              role="region"
              aria-label={t("search.unreachableDetailsLabel")}
              className="mt-1 rounded-lg border border-border/70 bg-popover px-2.5 py-1.5 text-[12px] leading-4 text-popover-foreground"
              style={{
                backgroundColor: "var(--goat2-overlay-surface-solid, var(--popover))",
                borderColor: "var(--goat2-overlay-border, var(--border))",
                boxShadow: "var(--goat2-overlay-shadow-tooltip)",
              }}
            >
              <ul className="flex flex-col gap-1">
                {unavailableHosts.map((host) => (
                  <li key={host.host} className="truncate text-muted-foreground">
                    {t(
                      host.reason === "timed_out"
                        ? "search.hostDetailTimedOut"
                        : "search.hostDetailOffline",
                      { machine: host.name },
                    )}
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
        </div>
      ) : null}

      {/* Indexing progress note while index is still building. */}
      {showIndexing && indexProgress ? (
        <div
          data-testid="search-indexing-progress-row"
          className={`${pxClass} py-1.5 text-[12px] leading-4 text-muted-foreground select-none`}
        >
          {t("search.indexingProgress", {
            indexed: indexProgress.indexed,
            total: indexProgress.total,
          })}
        </div>
      ) : null}

      {/* Verdict 95: ONE non-focusable 12 px muted row OUTSIDE role="listbox" (NOT a live region, never in arrow order). */}
      {showCapped ? (
        <div
          data-testid="search-results-capped-row"
          className={`${pxClass} py-1.5 text-[12px] leading-4 text-muted-foreground select-none`}
        >
          {cappedText}
        </div>
      ) : null}

      {/* Single polite live region for capped + unreachable set announcements (never on the visible rows themselves; stays mounted across pending transitions). */}
      <div
        role="status"
        aria-live="polite"
        aria-atomic="true"
        data-testid="search-status-live-region"
        className="sr-only"
      >
        {liveMessage}
      </div>
    </div>
  );
}
