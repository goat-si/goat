import type { LegendListRef } from "@legendapp/list/react-native";
import { useRef, useState, type RefObject } from "react";
import { Platform } from "react-native";
import {
  resolveThreadFeedReflowAnchor,
  resolveThreadFeedReflowOffset,
  resolveThreadFeedReflowScroll,
  type ThreadFeedReflowAnchor,
} from "../thread-feed-live-follow";
import { FEED_PADDING_TOP, FEED_REFLOW_HOLD_MS, FEED_REFLOW_SETTLE_MS } from "./constants";

/**
 * Holds the reader's place while a width change re-wraps the rows: captures an anchor before the
 * reflow, follows the end or restores the anchored row once re-measures settle.
 */
export function useThreadFeedReflow(input: {
  readonly listRef: RefObject<LegendListRef | null>;
  readonly userScrollSessionRef: RefObject<boolean>;
  readonly endFollowEnabledRef: RefObject<boolean>;
  readonly listMountKey: string;
  readonly anchorTopInset: number;
}) {
  const { listRef, userScrollSessionRef, endFollowEnabledRef, listMountKey, anchorTopInset } =
    input;
  // Capture the reader's anchor before width reflow; LegendList thresholds see only new geometry.
  // iOS preserves it during re-measures. Android restores after because following disables MVCP.
  // undefined means no reflow; null means reflow with nothing to restore.
  const reflowAnchorRef = useRef<ThreadFeedReflowAnchor | null | undefined>(undefined);
  const reflowAnchorsSizeChanges = Platform.OS === "ios";
  const [reflowFollowsEnd, setReflowFollowsEnd] = useState(false);
  const reflowSettleTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const listHeaderSizeRef = useRef(0);
  const loadedListKeyRef = useRef<string | null>(null);
  const cancelReflow = () => {
    if (reflowAnchorRef.current === undefined) return;
    reflowAnchorRef.current = undefined;
    setReflowFollowsEnd(false);
  };
  const reflowLayout = () => ({
    rowsTop: FEED_PADDING_TOP + listHeaderSizeRef.current,
    headerInset: anchorTopInset,
  });
  const settleReflow = () => {
    reflowSettleTimerRef.current = null;
    const anchor = reflowAnchorRef.current;
    cancelReflow();
    const list = listRef.current;
    if (reflowAnchorsSizeChanges || !anchor || anchor === "end" || !list) return;
    if (userScrollSessionRef.current) return;
    if (loadedListKeyRef.current !== listMountKey) return;
    const target = resolveThreadFeedReflowScroll(anchor, list.getState(), reflowLayout());
    if (target) void list.scrollToIndex({ ...target, viewPosition: 0, animated: false });
  };
  const beginReflow = () => {
    // Until the list loads, its own initial end positioning owns the offset.
    if (loadedListKeyRef.current !== listMountKey) return;
    if (reflowAnchorRef.current === undefined) {
      const listState = listRef.current?.getState();
      const anchor =
        listState && !userScrollSessionRef.current
          ? resolveThreadFeedReflowAnchor(listState, reflowLayout(), endFollowEnabledRef.current)
          : null;
      reflowAnchorRef.current = anchor;
      if (anchor === "end" && !reflowAnchorsSizeChanges) {
        // The list may already have judged the first new sizes against its own threshold, so
        // pin the end once; the lifted threshold keeps it there as later rows re-measure.
        setReflowFollowsEnd(true);
        void listRef.current?.scrollToEnd({ animated: false });
      }
    }
    // Every re-measure restarts the countdown.
    if (reflowSettleTimerRef.current !== null) clearTimeout(reflowSettleTimerRef.current);
    reflowSettleTimerRef.current = setTimeout(
      settleReflow,
      reflowAnchorsSizeChanges ? FEED_REFLOW_HOLD_MS : FEED_REFLOW_SETTLE_MS,
    );
  };

  const holdReflowAnchor = () => {
    const anchor = reflowAnchorRef.current;
    if (anchor === "end") return Number.POSITIVE_INFINITY;
    const list = listRef.current;
    return anchor && list
      ? resolveThreadFeedReflowOffset(anchor, list.getState(), reflowLayout())
      : undefined;
  };
  return {
    loadedListKeyRef,
    listHeaderSizeRef,
    reflowAnchorsSizeChanges,
    reflowFollowsEnd,
    reflowSettleTimerRef,
    cancelReflow,
    beginReflow,
    holdReflowAnchor,
  };
}
