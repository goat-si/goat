import { useRef, useState } from "react";
import type { NativeScrollEvent, NativeSyntheticEvent } from "react-native";

import { nextAutoLoadEarlierPageKey } from "../threads/thread-feed-landing";
import type { ThreadFeedHistoryControls } from "../threads/ThreadFeedLoadEarlierControl";
import { goatBotListAtEnd } from "./goatBotListEnd";

/** LegendList keeps the first visible row in place as rows arrive above it or change size. */
const HOLD_VISIBLE_ROWS = { data: true, size: true } as const;

interface EarlierHistoryGesture {
  /** The list finished opening at the end (its onLoad). */
  loaded: boolean;
  /** The person is dragging (or flinging) the list and has not asked for a page in this gesture yet. */
  armed: boolean;
  /** The page this chat last asked for, so one page is never asked for twice. */
  lastPageKey: string | null;
  lastOffsetY: number;
}

/**
 * Loads a Bot chat's earlier messages as the person drags up toward the top, with the thread feed's guards
 * (nextAutoLoadEarlierPageKey): only after the list opened at the end, only from a drag the person started and
 * only while scrolling up, once per page, never while a page loads or after a failure (Retry asks again). While
 * the person reads above the end the list holds its visible rows (maintainVisibleContentPosition), so a page
 * that lands above them, or a reply that streams in below, leaves them where they are.
 */
export function useGoatBotEarlierHistory(input: {
  readonly controls: ThreadFeedHistoryControls | undefined;
  /** The conversation shown; a new one starts over. */
  readonly threadKey: string;
  readonly itemCount: number;
}) {
  const { controls, threadKey, itemCount } = input;
  const gestureRef = useRef<EarlierHistoryGesture>({
    loaded: false,
    armed: false,
    lastPageKey: null,
    lastOffsetY: 0,
  });
  const gestureKeyRef = useRef(threadKey);
  const [readingAboveEnd, setReadingAboveEnd] = useState(false);
  // Read only from the list's handlers, never while rendering.
  const state = () => {
    if (gestureKeyRef.current !== threadKey) {
      gestureKeyRef.current = threadKey;
      gestureRef.current = { ...gestureRef.current, armed: false, lastPageKey: null };
    }
    return gestureRef.current;
  };
  const loadEarlier = () => {
    if (!controls || controls.loading || !controls.hasMoreHistory) return;
    controls.onLoadEarlier();
  };
  const onScroll = (event: NativeSyntheticEvent<NativeScrollEvent>) => {
    const { contentOffset, contentSize, layoutMeasurement } = event.nativeEvent;
    const current = state();
    const offsetY = contentOffset.y;
    const upward = offsetY < current.lastOffsetY;
    current.lastOffsetY = offsetY;
    const atEnd = goatBotListAtEnd({
      offsetY,
      viewportHeight: layoutMeasurement.height,
      contentHeight: contentSize.height,
    });
    // Only leave end-follow when the person actually dragged/flung away from the bottom;
    // programmatic content growth during streaming must never flip readingAboveEnd on and
    // fight maintainScrollAtEnd.
    if (atEnd) {
      if (readingAboveEnd) setReadingAboveEnd(false);
    } else if (current.armed && !readingAboveEnd) {
      setReadingAboveEnd(true);
    }
    if (!controls || !upward) return;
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
      followsEnd: atEnd,
      distanceFromTop: Math.max(0, offsetY),
      contentLength: contentSize.height,
      scrollLength: layoutMeasurement.height,
    });
    if (pageKey === null) return;
    current.lastPageKey = pageKey;
    current.armed = false;
    controls.onLoadEarlier();
  };
  // Only the person's own gesture asks: a drag, and the fling that continues it, once the list opened.
  const arm = () => {
    const current = state();
    current.armed = current.loaded;
  };
  const disarm = () => {
    state().armed = false;
  };
  return {
    onScroll,
    onScrollBeginDrag: arm,
    onScrollEndDrag: disarm,
    onMomentumScrollBegin: arm,
    onMomentumScrollEnd: disarm,
    onLoad: () => {
      const current = state();
      current.loaded = true;
      current.armed = false;
    },
    /** The Load earlier and Retry button. */
    loadEarlier,
    readingAboveEnd,
    maintainVisibleContentPosition: readingAboveEnd ? HOLD_VISIBLE_ROWS : undefined,
  };
}
