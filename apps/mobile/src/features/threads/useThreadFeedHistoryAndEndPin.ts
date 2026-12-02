import { useEffect, useLayoutEffect, useRef, type RefObject } from "react";
import type { NativeScrollEvent, NativeSyntheticEvent } from "react-native";
import type { LegendListRef } from "@legendapp/list/react-native";

import { nextAutoLoadEarlierPageKey } from "./thread-feed-landing";
import type { ThreadFeedLiveFollowEvent } from "./thread-feed-live-follow";
import type { ThreadFeedHistoryControls } from "./ThreadFeedLoadEarlierControl";

interface UseThreadFeedHistoryAndEndPinOptions {
  readonly listRef: RefObject<LegendListRef | null>;
  readonly loadedListKeyRef: RefObject<string | null>;
  readonly userScrollSessionRef: RefObject<boolean>;
  readonly listMountKey: string;
  readonly feedThreadKey: string;
  readonly feedLength: number;
  readonly anchorTopInset: number;
  readonly settling: boolean;
  readonly followsEnd: boolean;
  readonly jumpReady: boolean;
  readonly disclosureToggleSettling: boolean;
  readonly historyControls?: ThreadFeedHistoryControls;
  readonly reportHeaderMaterialVisibility: (visible: boolean) => void;
  readonly reportLanding: (loaded: boolean) => void;
  readonly transitionEndFollow: (event: ThreadFeedLiveFollowEvent) => void;
}

/**
 * Coordinates mobile feed bottom end-pinning on async row growth, load-earlier
 * anchor preservation (exiting end-follow before prepends), and anti-cascade
 * scroll-up history auto-loading.
 */
export function useThreadFeedHistoryAndEndPin(options: UseThreadFeedHistoryAndEndPinOptions) {
  const followsEndRef = useRef(options.followsEnd);
  const disclosureToggleSettlingRef = useRef(options.disclosureToggleSettling);
  const endPinFrameRef = useRef<number | null>(null);
  const loadingEarlierRef = useRef(false);
  const sawHistoryLoadingRef = useRef(false);
  const loadEarlierSettleFrameRef = useRef<number | null>(null);
  const autoLoadArmedRef = useRef(false);
  const autoLoadedPageKeyRef = useRef<string | null>(null);

  const historyLoading = options.historyControls?.loading ?? false;
  const historyLoadingRef = useRef(historyLoading);
  const historyCursor = options.historyControls?.cursor ?? null;
  const historyHasMore = options.historyControls?.hasMoreHistory ?? false;
  const historyError = options.historyControls?.error ?? null;
  const prevHistoryCursorRef = useRef(historyCursor);

  const cancelEndPin = () => {
    if (endPinFrameRef.current === null) return;
    cancelAnimationFrame(endPinFrameRef.current);
    endPinFrameRef.current = null;
  };

  const clearLoadEarlierGuard = () => {
    if (loadEarlierSettleFrameRef.current !== null) {
      cancelAnimationFrame(loadEarlierSettleFrameRef.current);
      loadEarlierSettleFrameRef.current = null;
    }
    sawHistoryLoadingRef.current = false;
    loadingEarlierRef.current = false;
  };

  // oxlint-disable-next-line goat/react-effect-budget -- Keeps imperative scroll/RAF guards synced with committed follow and history-load state.
  useLayoutEffect(() => {
    followsEndRef.current = options.followsEnd;
    disclosureToggleSettlingRef.current = options.disclosureToggleSettling;
    historyLoadingRef.current = historyLoading;
    const cursorChanged = prevHistoryCursorRef.current !== historyCursor;
    prevHistoryCursorRef.current = historyCursor;
    if (historyLoading) {
      if (loadEarlierSettleFrameRef.current !== null) {
        cancelAnimationFrame(loadEarlierSettleFrameRef.current);
        loadEarlierSettleFrameRef.current = null;
      }
      sawHistoryLoadingRef.current = true;
      loadingEarlierRef.current = true;
      return;
    }
    if (
      loadingEarlierRef.current &&
      (sawHistoryLoadingRef.current || cursorChanged || !historyHasMore || historyError !== null)
    ) {
      sawHistoryLoadingRef.current = false;
      if (loadEarlierSettleFrameRef.current !== null) {
        cancelAnimationFrame(loadEarlierSettleFrameRef.current);
      }
      loadEarlierSettleFrameRef.current = requestAnimationFrame(() => {
        loadEarlierSettleFrameRef.current = null;
        loadingEarlierRef.current = false;
      });
    }
  }, [
    options.followsEnd,
    options.disclosureToggleSettling,
    historyLoading,
    historyCursor,
    historyHasMore,
    historyError,
  ]);

  // oxlint-disable-next-line goat/react-effect-budget -- Cancels pending end-pin and load-earlier settle frames when the feed unmounts.
  useEffect(
    () => () => {
      if (endPinFrameRef.current !== null) cancelAnimationFrame(endPinFrameRef.current);
      if (loadEarlierSettleFrameRef.current !== null) {
        cancelAnimationFrame(loadEarlierSettleFrameRef.current);
      }
    },
    [],
  );

  const triggerLoadEarlier = () => {
    const history = options.historyControls;
    if (!history || history.loading || !history.hasMoreHistory || history.cursor === null) return;
    cancelEndPin();
    autoLoadArmedRef.current = false;
    if (loadEarlierSettleFrameRef.current !== null) {
      cancelAnimationFrame(loadEarlierSettleFrameRef.current);
      loadEarlierSettleFrameRef.current = null;
    }
    sawHistoryLoadingRef.current = false;
    loadingEarlierRef.current = true;
    followsEndRef.current = false;
    options.transitionEndFollow({ type: "load-earlier" });
    history.onLoadEarlier();
    // If onLoadEarlier returned noop/busy without starting a load, release the guard on the next frame.
    loadEarlierSettleFrameRef.current = requestAnimationFrame(() => {
      loadEarlierSettleFrameRef.current = null;
      if (!historyLoadingRef.current && !sawHistoryLoadingRef.current) {
        loadingEarlierRef.current = false;
      }
    });
  };

  const handleScroll = (event: NativeSyntheticEvent<NativeScrollEvent>) => {
    const distanceFromTop = Math.max(0, event.nativeEvent.contentOffset.y + options.anchorTopInset);
    options.reportHeaderMaterialVisibility(distanceFromTop > 6);
    options.reportLanding(options.loadedListKeyRef.current === options.listMountKey);
    const listState = options.listRef.current?.getState();
    if (!listState) return;
    if (!loadingEarlierRef.current && !historyLoading) {
      options.transitionEndFollow({
        type: "scroll",
        isAtEnd: listState.isAtEnd,
        userScrollSessionActive: options.userScrollSessionRef.current,
      });
    }
    const history = options.historyControls;
    if (!history) return;
    const nextPageKey = nextAutoLoadEarlierPageKey({
      cursor: history.cursor,
      hasMoreHistory: history.hasMoreHistory,
      loading: history.loading || loadingEarlierRef.current,
      hasError: history.error !== null,
      userScrolling: options.userScrollSessionRef.current,
      autoLoadArmed: autoLoadArmedRef.current,
      threadKey: options.feedThreadKey,
      feedLength: options.feedLength,
      lastTriggeredKey: autoLoadedPageKeyRef.current,
      settling: options.settling,
      listLoaded: options.loadedListKeyRef.current === options.listMountKey,
      followsEnd: options.followsEnd,
      distanceFromTop,
      contentLength: listState.contentLength,
      scrollLength: listState.scrollLength,
    });
    if (!nextPageKey) return;
    autoLoadedPageKeyRef.current = nextPageKey;
    triggerLoadEarlier();
  };

  const handleItemSizeGrowth = (info: { size: number; previous: number }) => {
    if (
      info.size <= info.previous ||
      !options.followsEnd ||
      options.userScrollSessionRef.current ||
      options.disclosureToggleSettling ||
      loadingEarlierRef.current ||
      historyLoading ||
      options.jumpReady ||
      endPinFrameRef.current !== null
    ) {
      return;
    }
    const state = options.listRef.current?.getState();
    const distanceFromEnd = state
      ? Math.max(0, state.contentLength - state.scrollLength - state.scroll)
      : 0;
    if (!state || state.contentLength <= state.scrollLength || distanceFromEnd <= 2) {
      return;
    }
    endPinFrameRef.current = requestAnimationFrame(() => {
      endPinFrameRef.current = null;
      if (
        !followsEndRef.current ||
        options.userScrollSessionRef.current ||
        disclosureToggleSettlingRef.current ||
        loadingEarlierRef.current
      ) {
        return;
      }
      const latestState = options.listRef.current?.getState();
      if (
        !latestState ||
        latestState.contentLength <= latestState.scrollLength ||
        Math.max(0, latestState.contentLength - latestState.scrollLength - latestState.scroll) <= 2
      ) {
        return;
      }
      void options.listRef.current?.scrollToEnd({ animated: false });
    });
  };

  const onUserScrollBegin = () => {
    cancelEndPin();
    if (!historyLoading) {
      clearLoadEarlierGuard();
      autoLoadArmedRef.current = true;
    }
  };

  const onEndFollowReset = () => {
    cancelEndPin();
    clearLoadEarlierGuard();
    autoLoadArmedRef.current = false;
  };

  const onEndFollowDisabled = () => {
    cancelEndPin();
    followsEndRef.current = false;
  };

  const onDisclosureSettlingChange = (active: boolean) => {
    if (active) cancelEndPin();
    disclosureToggleSettlingRef.current = active;
  };

  return {
    triggerLoadEarlier,
    handleScroll,
    handleItemSizeGrowth,
    onUserScrollBegin,
    onEndFollowReset,
    onEndFollowDisabled,
    onDisclosureSettlingChange,
  };
}
