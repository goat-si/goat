import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { NativeScrollEvent, NativeSyntheticEvent } from "react-native";

import { nextAutoLoadEarlierPageKey } from "../threads/thread-feed-landing";
import type { ThreadFeedHistoryControls } from "../threads/ThreadFeedLoadEarlierControl";
import { goatBotListAtEnd } from "./goatBotListEnd";

/** LegendList keeps the first visible row in place as rows arrive above it or change size. */
const HOLD_VISIBLE_ROWS = { data: true, size: true } as const;
/** Bridge the native drag-end -> momentum-begin handoff so flicks to the top stay armed. */
const USER_SCROLL_SETTLE_MS = 160;
/** Pull distance past the top edge (pt) that triggers earlier-history loading on short chats. */
const TOP_OVERSCROLL_TRIGGER_PX = 16;

interface EarlierHistoryGesture {
  /** The list finished opening at the end (its onLoad). */
  loaded: boolean;
  /** The person is dragging (or flinging) the list and has not asked for a page in this gesture yet. */
  armed: boolean;
  /** The person's finger is currently dragging the list. */
  dragging: boolean;
  /** A load-earlier request was just dispatched and may not yet be reflected in controls.loading. */
  pendingLoad: boolean;
  /** The page this chat last asked for, so one page is never asked for twice before it settles. */
  lastPageKey: string | null;
  lastOffsetY: number | null;
}

/**
 * Loads a Bot chat's earlier messages as the person drags up toward the top (or overscrolls past
 * the top edge on short chats), with the thread feed's guards (nextAutoLoadEarlierPageKey): only
 * after the list opened at the end, only from a drag the person started and only while scrolling
 * up, once per page, never while a page loads or after a failure (Retry asks again). While the
 * person reads above the end or loads an earlier page the list holds its visible rows
 * (maintainVisibleContentPosition), so a page that lands above them, or a reply that streams in
 * below, leaves them where they are.
 */
export function useGoatBotEarlierHistory(input: {
  readonly controls: ThreadFeedHistoryControls | undefined;
  /** The conversation shown; a new one starts over. */
  readonly threadKey: string;
  readonly itemCount: number;
  /** Top content inset when the list scrolls under a transparent iOS header. */
  readonly topInset?: number;
}) {
  const { controls, threadKey, itemCount, topInset = 0 } = input;
  const gestureRef = useRef<EarlierHistoryGesture>({
    loaded: false,
    armed: false,
    dragging: false,
    pendingLoad: false,
    lastPageKey: null,
    lastOffsetY: null,
  });
  const gestureKeyRef = useRef(threadKey);
  const settleTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingLoadFrameRef = useRef<number | null>(null);
  const prevLoadingRef = useRef(controls?.loading ?? false);
  const loadingRef = useRef(controls?.loading ?? false);
  const [readingAboveEndFor, setReadingAboveEndFor] = useState<string | null>(null);
  const readingAboveEnd = readingAboveEndFor === threadKey;
  const setReadingAboveEnd = (next: boolean) => setReadingAboveEndFor(next ? threadKey : null);

  const clearSettleTimer = () => {
    if (settleTimerRef.current !== null) {
      clearTimeout(settleTimerRef.current);
      settleTimerRef.current = null;
    }
  };
  const clearPendingLoadFrame = () => {
    if (pendingLoadFrameRef.current !== null && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(pendingLoadFrameRef.current);
    }
    pendingLoadFrameRef.current = null;
  };

  // oxlint-disable-next-line goat/react-effect-budget -- Syncs the imperative scroll/load guards with committed loading and error transitions.
  useLayoutEffect(() => {
    const loading = controls?.loading ?? false;
    const error = controls?.error ?? null;
    const wasLoading = prevLoadingRef.current;
    prevLoadingRef.current = loading;
    loadingRef.current = loading;
    if (loading) {
      gestureRef.current.pendingLoad = false;
      clearPendingLoadFrame();
    } else if (wasLoading && error === null) {
      // A load finished cleanly; clear lastPageKey so an interrupted/busy/empty page never locks out future drags.
      gestureRef.current.pendingLoad = false;
      gestureRef.current.lastPageKey = null;
    }
  }, [controls?.loading, controls?.error]);

  // oxlint-disable-next-line goat/react-effect-budget -- Cancels pending scroll-settle timers and load-guard frames on unmount.
  useEffect(
    () => () => {
      clearSettleTimer();
      clearPendingLoadFrame();
    },
    [],
  );

  // Read only from the list's handlers, never while rendering.
  const state = () => {
    if (gestureKeyRef.current !== threadKey) {
      gestureKeyRef.current = threadKey;
      clearSettleTimer();
      clearPendingLoadFrame();
      gestureRef.current = {
        ...gestureRef.current,
        armed: false,
        dragging: false,
        pendingLoad: false,
        lastPageKey: null,
        lastOffsetY: null,
      };
    }
    return gestureRef.current;
  };
  const requestLoadEarlier = () => {
    if (!controls || controls.loading || !controls.hasMoreHistory) return;
    const current = state();
    current.pendingLoad = true;
    clearPendingLoadFrame();
    if (typeof requestAnimationFrame === "function") {
      pendingLoadFrameRef.current = requestAnimationFrame(() => {
        pendingLoadFrameRef.current = null;
        if (!loadingRef.current) {
          gestureRef.current.pendingLoad = false;
        }
      });
    }
    if (!readingAboveEnd) setReadingAboveEnd(true);
    controls.onLoadEarlier();
  };
  const loadEarlier = () => {
    requestLoadEarlier();
  };
  const onScroll = (event: NativeSyntheticEvent<NativeScrollEvent>) => {
    const { contentOffset, contentSize, layoutMeasurement, contentInset } = event.nativeEvent;
    const current = state();
    const offsetY = contentOffset.y;
    const effectiveTopInset = Math.max(topInset, contentInset?.top ?? 0);
    const effectiveOffsetY = offsetY + effectiveTopInset;
    const upward =
      current.lastOffsetY === null ? effectiveOffsetY < 0 : offsetY < current.lastOffsetY;
    current.lastOffsetY = offsetY;
    const atEnd = goatBotListAtEnd({
      offsetY,
      viewportHeight: layoutMeasurement.height,
      contentHeight: contentSize.height,
    });
    const loadingInFlight = Boolean(controls?.loading) || current.pendingLoad;
    // Only leave end-follow when the person actually dragged/flung away from the bottom;
    // programmatic content growth during streaming must never flip readingAboveEnd on and
    // fight maintainScrollAtEnd. Keep readingAboveEnd active while an earlier page is loading
    // so short-list spring-back cannot re-enable maintainScrollAtEnd before prepended rows land.
    if (atEnd && !loadingInFlight) {
      if (readingAboveEnd) setReadingAboveEnd(false);
    } else if (!atEnd && current.armed && !readingAboveEnd) {
      setReadingAboveEnd(true);
    }
    if (!controls || !upward) return;
    const distanceFromTop = Math.max(0, effectiveOffsetY);
    const shortContent = contentSize.height <= layoutMeasurement.height;
    // Intentional upward overscroll past the top edge (or dragging to the very top of a
    // near-viewport chat whose top still falls inside GOAT_BOT_AT_END_FRACTION) asks for earlier
    // history even though atEnd / shortContent would otherwise suppress scroll-up prefetch.
    const intentionalTopPull =
      current.dragging &&
      (effectiveOffsetY <= -TOP_OVERSCROLL_TRIGGER_PX || (!shortContent && effectiveOffsetY <= 0));
    const pageKey = nextAutoLoadEarlierPageKey({
      cursor: controls.cursor ?? null,
      hasMoreHistory: controls.hasMoreHistory,
      loading: controls.loading,
      hasError: controls.error !== null,
      userScrolling: current.armed,
      autoLoadArmed: current.armed,
      threadKey,
      feedLength: itemCount,
      lastTriggeredKey: current.lastPageKey,
      settling: false,
      listLoaded: current.loaded,
      followsEnd: intentionalTopPull ? false : atEnd,
      distanceFromTop,
      contentLength: intentionalTopPull
        ? Math.max(contentSize.height, layoutMeasurement.height + 1)
        : contentSize.height,
      scrollLength: layoutMeasurement.height,
    });
    if (pageKey === null) return;
    current.lastPageKey = pageKey;
    current.armed = false;
    requestLoadEarlier();
  };
  // Only the person's own gesture asks: a drag, and the fling that continues it, once the list opened.
  const onScrollBeginDrag = () => {
    clearSettleTimer();
    const current = state();
    current.dragging = true;
    current.armed = current.loaded;
  };
  const onScrollEndDrag = () => {
    const current = state();
    current.dragging = false;
    clearSettleTimer();
    // Keep armed briefly across the native drag-end -> momentum-begin handoff.
    settleTimerRef.current = setTimeout(() => {
      settleTimerRef.current = null;
      if (!gestureRef.current.dragging) gestureRef.current.armed = false;
    }, USER_SCROLL_SETTLE_MS);
  };
  const onMomentumScrollBegin = () => {
    clearSettleTimer();
    const current = state();
    current.armed = current.loaded;
  };
  const onMomentumScrollEnd = () => {
    clearSettleTimer();
    const current = state();
    current.dragging = false;
    current.armed = false;
  };
  return {
    onScroll,
    // Native paging also sets readingAboveEnd. RN will not see the
    // return-to-bottom scroll if a rich reply then takes over the feed.
    onNativePinnedChange: (pinned: boolean) => {
      if (pinned) setReadingAboveEnd(false);
    },
    onScrollBeginDrag,
    onScrollEndDrag,
    onMomentumScrollBegin,
    onMomentumScrollEnd,
    onLoad: () => {
      clearSettleTimer();
      const current = state();
      current.loaded = true;
      current.armed = false;
      current.dragging = false;
    },
    /** The Load earlier and Retry button. */
    loadEarlier,
    readingAboveEnd,
    maintainVisibleContentPosition: readingAboveEnd ? HOLD_VISIBLE_ROWS : undefined,
  };
}
