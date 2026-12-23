// Sidebar thread search results + Verdict 95/97 footer rows outside role="listbox".
import { useEffect, useRef, type ReactNode } from "react";
import { LegendList, type LegendListRef } from "@legendapp/list/react";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import type {
  PaletteThreadSearchProgress,
  PaletteUnavailableSearchHost,
} from "../palette/search.ts";
import { SearchStatusFooter } from "../palette/SearchStatusFooter.tsx";
import { useWebT } from "../i18n/index.ts";
import {
  SIDEBAR_VIRTUALIZE_THRESHOLD,
  ESTIMATED_THREAD_ROW_SIZE,
  ESTIMATED_SIDEBAR_LIST_SIZE,
  VIRTUAL_DRAW_DISTANCE,
} from "./ThreadSidebarVirtualList.tsx";
import "../motion/microMotion.css";

const SETSIZE_MARKER = "data-goat2-capped-setsize";

export interface SidebarSearchResultsProps {
  readonly titleTail?: { remaining: number; loading: boolean; failed: boolean; more: () => void } | null;
  readonly searchResults: readonly EnvironmentThreadShell[];
  readonly keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string;
  readonly highlightedIndex: number;
  readonly renderResult: (thread: EnvironmentThreadShell, index: number) => ReactNode;
  readonly extraData: unknown;
  readonly isPending: boolean;
  readonly failed: boolean;
  readonly hasMore: boolean;
  readonly unavailableHosts: ReadonlyArray<PaletteUnavailableSearchHost>;
  readonly allHostsFailed: boolean;
  readonly indexProgress?: PaletteThreadSearchProgress | null | undefined;
  readonly retryingHosts: boolean;
  readonly onRetryFailedPeers: () => void;
  readonly onRetryAll: () => void;
}

export function SidebarSearchResults(props: SidebarSearchResultsProps) {
  const t = useWebT();
  const {
    searchResults,
    keyOf,
    highlightedIndex,
    renderResult,
    extraData,
    isPending,
    failed,
    hasMore,
    unavailableHosts,
    allHostsFailed,
    indexProgress = null,
    retryingHosts,
    onRetryFailedPeers,
    onRetryAll,
  } = props;
  const searchFailed = failed && !allHostsFailed;
  const hasIndexingProgress =
    indexProgress !== null && indexProgress.total > 0 && indexProgress.indexed < indexProgress.total;
  const capped = !isPending && !allHostsFailed && !searchFailed && hasMore && searchResults.length > 0;

  // Keep the observer on the list root as hydrated hits enter or leave a capped result set.
  const attachResults = (root: HTMLDivElement | null) => {
    if (!root) return;
    const sync = () => {
      const options = root.querySelectorAll<HTMLElement>('[role="option"]');
      for (const option of options) {
        if (capped) {
          option.setAttribute("aria-setsize", "-1");
          option.setAttribute(SETSIZE_MARKER, "1");
        } else if (option.hasAttribute(SETSIZE_MARKER)) {
          option.removeAttribute("aria-setsize");
          option.removeAttribute(SETSIZE_MARKER);
        }
      }
    };
    sync();
    if (typeof MutationObserver === "undefined") return;
    const observer = new MutationObserver(sync);
    observer.observe(root, { childList: true, subtree: true });
    return () => observer.disconnect();
  };

  const showEmptyFallback =
    searchResults.length === 0 &&
    (isPending || (!allHostsFailed && !searchFailed && unavailableHosts.length === 0 && !hasIndexingProgress));

  return (
    <div ref={attachResults} className="flex min-h-0 flex-1 flex-col">
      {searchResults.length > 0 ? (
        searchResults.length >= SIDEBAR_VIRTUALIZE_THRESHOLD ? (
          <ThreadSidebarVirtualSearchList
            results={searchResults}
            keyOf={keyOf}
            highlightedIndex={highlightedIndex}
            renderResult={renderResult}
            extraData={extraData}
          />
        ) : (
          <ul
            id="sidebar-thread-search-results"
            role="listbox"
            aria-label={t("sidebar.list.searchResultsAria")}
            className="flex flex-col gap-px"
          >
            {searchResults.map(renderResult)}
          </ul>
        )
      ) : showEmptyFallback ? (
        isPending ? (
          <div
            role="status"
            aria-busy="true"
            data-sidebar-search-loading=""
            className="flex flex-col gap-2 px-2 py-3"
          >
            <span className="sr-only">{t("sidebar.search.searching")}</span>
            <div data-goat-skeleton-delay="" aria-hidden="true" className="flex flex-col gap-2.5">
              {[0, 1, 2].map((index) => (
                <div key={index} className="flex flex-col gap-1.5 px-1">
                  <span
                    className="goat2-skeleton-bar h-3"
                    style={{ width: index === 0 ? "78%" : index === 1 ? "62%" : "70%" }}
                  />
                  <span
                    className="goat2-skeleton-bar h-2.5"
                    style={{ width: index === 0 ? "46%" : index === 1 ? "54%" : "40%" }}
                  />
                </div>
              ))}
            </div>
          </div>
        ) : (
          <p role="status" className="px-2 py-6 text-center text-xs text-sidebar-muted-foreground">
            {t("sidebar.search.noResults")}
          </p>
        )
      ) : null}
      {props.titleTail ? (
        <button type="button" className="mx-1 min-h-7 shrink-0 rounded-md px-2 text-left text-xs tabular-nums text-sidebar-muted-foreground hover:bg-sidebar-accent"
          disabled={props.titleTail.loading} onClick={props.titleTail.more}>
          {props.titleTail.loading ? t("sidebar.projects.loading") : props.titleTail.failed ? t("sidebar.projects.retry")
            : t("sidebar.projects.showMore", { count: Math.min(20, props.titleTail.remaining) })}
        </button>
      ) : null}
      {/* Keep SearchStatusFooter mounted across pending query transitions so its live region and announcement history persist. */}
      <SearchStatusFooter
        visibleCount={searchResults.length}
        isPending={isPending}
        hasMore={hasMore}
        unavailableHosts={unavailableHosts}
        allHostsFailed={allHostsFailed}
        searchFailed={searchFailed}
        indexProgress={indexProgress}
        retryingHosts={retryingHosts}
        onRetryFailedPeers={onRetryFailedPeers}
        onRetryAll={onRetryAll}
        compact
      />
    </div>
  );
}

interface ThreadSidebarVirtualSearchListProps {
  readonly results: ReadonlyArray<EnvironmentThreadShell>;
  readonly keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string;
  readonly highlightedIndex: number;
  readonly renderResult: (thread: EnvironmentThreadShell, index: number) => ReactNode;
  readonly extraData: unknown;
}

function ThreadSidebarVirtualSearchList(props: ThreadSidebarVirtualSearchListProps) {
  const webT = useWebT();
  const listRef = useRef<LegendListRef | null>(null);

  // ratchet-allow react-effect-hooks -- keeps keyboard-highlighted search result scrolled into view in virtualized results
  useEffect(() => {
    if (props.highlightedIndex < 0 || props.highlightedIndex >= props.results.length) return;
    const existing = listRef.current?.getState?.().elementAtIndex(props.highlightedIndex);
    if (existing instanceof HTMLElement) {
      existing.scrollIntoView({ block: "nearest", inline: "nearest" });
      return;
    }
    void listRef.current?.scrollIndexIntoView?.({ index: props.highlightedIndex, animated: false });
  }, [props.highlightedIndex, props.results]);

  return (
    <div
      id="sidebar-thread-search-results"
      role="listbox"
      aria-label={webT("sidebar.list.searchResultsAria")}
      data-goat2-search-virtualized="true"
      className="flex min-h-0 flex-1 flex-col"
    >
      <LegendList<EnvironmentThreadShell>
        ref={listRef}
        data={props.results}
        keyExtractor={(thread) => props.keyOf(thread)}
        extraData={props.extraData}
        recycleItems={false}
        estimatedItemSize={ESTIMATED_THREAD_ROW_SIZE}
        estimatedListSize={ESTIMATED_SIDEBAR_LIST_SIZE}
        drawDistance={VIRTUAL_DRAW_DISTANCE}
        className="min-h-0 flex-1 overflow-x-hidden"
        style={{ height: "100%" }}
        renderItem={({ item, index }) => (
          <ul role="presentation" className="m-0 list-none p-0 pb-px">
            {props.renderResult(item, index)}
          </ul>
        )}
      />
    </div>
  );
}
