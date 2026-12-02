// Pre-prepend scroll anchor capture & restoration for "Load earlier" history expansion.
// Works harmoniously with LegendList's maintainVisibleContentPosition without double-shifting.
import { useLayoutEffect, useRef, type RefObject } from "react";
import type { LegendListRef } from "@legendapp/list/react";
import type { TimelineViewport } from "../../../components/chat/timelineViewport.ts";

export interface PrependScrollAnchor {
  readonly scrollTop: number;
  readonly scrollHeight: number;
  readonly anchorRowId: string | null;
  readonly anchorViewportOffset: number | null;
  readonly prevFirstSeq: number | null;
  readonly prevLineCount: number;
}

/**
 * Captures the reader's current scroll position and topmost visible row immediately before
 * older turns are prepended (either from the local bottom-tail window or a host read_page).
 */
export function capturePrependScrollAnchor(
  scrollNode: HTMLElement | null,
  prevFirstSeq: number | null,
  prevLineCount: number,
): PrependScrollAnchor | null {
  if (!scrollNode) return null;
  const scrollRect = scrollNode.getBoundingClientRect();
  let anchorRowId: string | null = null;
  let anchorViewportOffset: number | null = null;

  const rowNodes = scrollNode.querySelectorAll<HTMLElement>("[data-timeline-row-id]");
  for (const rowNode of rowNodes) {
    const rect = rowNode.getBoundingClientRect();
    if (rect.height <= 0 && rect.width <= 0) continue;
    if (rect.bottom > scrollRect.top + 1) {
      const id = rowNode.dataset.timelineRowId;
      if (id) {
        anchorRowId = id;
        anchorViewportOffset = rect.top - scrollRect.top;
        break;
      }
    }
  }

  return {
    scrollTop: scrollNode.scrollTop,
    scrollHeight: scrollNode.scrollHeight,
    anchorRowId,
    anchorViewportOffset,
    prevFirstSeq,
    prevLineCount,
  };
}

/**
 * Restores the exact reading scroll position after older rows have been prepended.
 * Prefers pinning the captured DOM anchor row to its exact viewport offset; falls back to
 * `scrollHeight` delta when rows are virtualized/unmeasured, skipping adjustment if
 * LegendList's maintainVisibleContentPosition already compensated the scroll position.
 */
export function restorePrependScrollPosition(
  scrollNode: HTMLElement,
  anchor: PrependScrollAnchor,
): { readonly adjusted: boolean; readonly delta: number } {
  if (anchor.anchorRowId !== null && anchor.anchorViewportOffset !== null) {
    const escaped =
      typeof CSS !== "undefined" && typeof CSS.escape === "function"
        ? CSS.escape(anchor.anchorRowId)
        : anchor.anchorRowId.replaceAll("\\", "\\\\").replaceAll('"', '\\"');
    const anchorEl = scrollNode.querySelector<HTMLElement>(`[data-timeline-row-id="${escaped}"]`);
    if (anchorEl) {
      const rect = anchorEl.getBoundingClientRect();
      if (rect.height > 0 || rect.width > 0) {
        const scrollRect = scrollNode.getBoundingClientRect();
        const currentOffset = rect.top - scrollRect.top;
        const delta = currentOffset - anchor.anchorViewportOffset;
        if (Math.abs(delta) > 0.5) {
          scrollNode.scrollTop = Math.max(0, scrollNode.scrollTop + delta);
          return { adjusted: true, delta };
        }
        return { adjusted: false, delta: 0 };
      }
    }
  }

  const heightDelta = scrollNode.scrollHeight - anchor.scrollHeight;
  if (heightDelta <= 0) {
    return { adjusted: false, delta: 0 };
  }
  const expectedScrollTop = anchor.scrollTop + heightDelta;
  const remainingDelta = expectedScrollTop - scrollNode.scrollTop;
  // If LegendList's maintainVisibleContentPosition already shifted scrollTop by heightDelta, avoid double-shifting.
  if (Math.abs(remainingDelta) <= 1) {
    return { adjusted: false, delta: 0 };
  }
  scrollNode.scrollTop = Math.max(0, expectedScrollTop);
  return { adjusted: true, delta: remainingDelta };
}

export const PREPEND_ANCHOR_TIMEOUT_MS = 5_000;

export function useTimelinePrependAnchor(input: {
  readonly threadKey: string;
  readonly firstVisibleSeq: number | null;
  readonly visibleLineCount: number;
  readonly loading?: boolean;
  readonly error?: string | null;
  readonly listRef: RefObject<LegendListRef | null>;
  readonly viewportRef: RefObject<TimelineViewport | null>;
  readonly timeoutMs?: number;
}) {
  const {
    threadKey,
    firstVisibleSeq,
    visibleLineCount,
    loading = false,
    error = null,
    listRef,
    viewportRef,
    timeoutMs = PREPEND_ANCHOR_TIMEOUT_MS,
  } = input;
  const pendingRef = useRef<{ readonly threadKey: string; readonly anchor: PrependScrollAnchor } | null>(null);
  const frameRef = useRef<number | null>(null);
  const expiryTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const prevLoadingRef = useRef(loading);

  const cancelFrame = () => {
    if (frameRef.current !== null && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(frameRef.current);
      frameRef.current = null;
    }
  };

  const clearExpiryTimer = () => {
    if (expiryTimerRef.current !== null) {
      clearTimeout(expiryTimerRef.current);
      expiryTimerRef.current = null;
    }
  };

  const clearPendingAnchor = () => {
    cancelFrame();
    clearExpiryTimer();
    pendingRef.current = null;
  };

  const captureBeforeLoadEarlier = () => {
    cancelFrame();
    clearExpiryTimer();
    const scrollNode = viewportRef.current?.scrollNode ?? listRef.current?.getScrollableNode() ?? null;
    const anchor = capturePrependScrollAnchor(scrollNode, firstVisibleSeq, visibleLineCount);
    pendingRef.current = anchor ? { threadKey, anchor } : null;
    if (pendingRef.current && timeoutMs > 0) {
      expiryTimerRef.current = setTimeout(() => {
        expiryTimerRef.current = null;
        pendingRef.current = null;
      }, timeoutMs);
    }
  };

  // oxlint-disable-next-line goat/react-effect-budget -- synchronously restores reading scroll position when older turns prepend to the DOM
  useLayoutEffect(() => {
    const wasLoading = prevLoadingRef.current;
    prevLoadingRef.current = loading;

    const pending = pendingRef.current;
    if (!pending) return;
    if (pending.threadKey !== threadKey) {
      clearPendingAnchor();
      return;
    }

    // Only treat an actual decrease in firstVisibleSeq as a prepend; appended live lines grow
    // visibleLineCount without lowering firstVisibleSeq and must never snap the reader back.
    const prepended =
      firstVisibleSeq !== null &&
      pending.anchor.prevFirstSeq !== null &&
      firstVisibleSeq < pending.anchor.prevFirstSeq;
    if (!prepended) {
      if (error || (wasLoading && !loading)) {
        clearPendingAnchor();
      }
      return;
    }

    clearExpiryTimer();
    const scrollNode = viewportRef.current?.scrollNode ?? listRef.current?.getScrollableNode() ?? null;
    if (!scrollNode) {
      pendingRef.current = null;
      return;
    }

    const releaseHold = viewportRef.current?.holdProgrammaticScroll();
    restorePrependScrollPosition(scrollNode, pending.anchor);
    pendingRef.current = null;

    if (typeof requestAnimationFrame === "function") {
      cancelFrame();
      const captured = pending.anchor;
      frameRef.current = requestAnimationFrame(() => {
        frameRef.current = null;
        restorePrependScrollPosition(scrollNode, captured);
        releaseHold?.();
      });
      return () => {
        cancelFrame();
        releaseHold?.();
      };
    }

    releaseHold?.();
    return undefined;
  }, [error, firstVisibleSeq, listRef, loading, threadKey, viewportRef]);

  return {
    captureBeforeLoadEarlier,
    clearPendingAnchor,
  };
}
