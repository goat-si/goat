import { useThreadFeedHistoryAndEndPin } from "../useThreadFeedHistoryAndEndPin";
import { threadFeedTailSignature, useThreadFeedReturnLanding } from "../useThreadFeedReturnLanding";
import type { LegendListRef } from "@legendapp/list/react-native";
import type { MessageId } from "@goat2/contracts";
import { useEffect, useRef, useState, type RefObject } from "react";
import type { ThreadFeedLiveFollowEvent } from "../thread-feed-live-follow";
import { FEED_RETURN_HOLD_MS } from "./constants";
import type { ThreadFeedProps } from "./types";

/**
 * A reader's scroll session: drags and momentum that stop following the end, and the return
 * landing that shows the newest message after coming back with something new.
 */
export function useThreadFeedScrollSession(
  props: ThreadFeedProps,
  input: {
    readonly listRef: RefObject<LegendListRef | null>;
    readonly userScrollSessionRef: RefObject<boolean>;
    readonly userScrollSettleTimerRef: RefObject<ReturnType<typeof setTimeout> | null>;
    readonly clearUserScrollSettle: () => void;
    readonly historyAndEndPin: ReturnType<typeof useThreadFeedHistoryAndEndPin>;
    readonly transitionEndFollow: (event: ThreadFeedLiveFollowEvent) => void;
    readonly cancelReflow: () => void;
    readonly setDisclosureGap: (gap: null) => void;
    readonly setReleasedAnchorId: (id: MessageId | null) => void;
    readonly setLandedListKey: (key: string) => void;
    readonly listMountKey: string;
    readonly jumpToMessageId: MessageId | null | undefined;
  },
) {
  const {
    listRef,
    userScrollSessionRef,
    userScrollSettleTimerRef,
    clearUserScrollSettle,
    historyAndEndPin,
    transitionEndFollow,
    cancelReflow,
    setDisclosureGap,
    setReleasedAnchorId,
    setLandedListKey,
    listMountKey,
    jumpToMessageId,
  } = input;
  const [returnFollowsEnd, setReturnFollowsEnd] = useState(false);
  const returnHoldTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const returnFrameRef = useRef<number | null>(null);
  const holdReturnEnd = () => {
    if (returnHoldTimerRef.current !== null) clearTimeout(returnHoldTimerRef.current);
    returnHoldTimerRef.current = setTimeout(() => {
      returnHoldTimerRef.current = null;
      setReturnFollowsEnd(false);
    }, FEED_RETURN_HOLD_MS);
  };
  const releaseReturnHold = () => {
    if (returnFrameRef.current !== null) cancelAnimationFrame(returnFrameRef.current);
    returnFrameRef.current = null;
    if (returnHoldTimerRef.current === null) return;
    clearTimeout(returnHoldTimerRef.current);
    returnHoldTimerRef.current = null;
    setReturnFollowsEnd(false);
  };
  // Back from another app or screen with something new: show the newest message and follow it.
  const landAtLatest = () => {
    clearUserScrollSettle();
    historyAndEndPin.onEndFollowReset();
    userScrollSessionRef.current = false;
    setDisclosureGap(null);
    cancelReflow();
    setReleasedAnchorId(props.anchorMessageId);
    transitionEndFollow({ type: "reset" });
    // Rows the resync appended have only estimated sizes; follow the end however far they grow.
    setReturnFollowsEnd(true);
    holdReturnEnd();
    if (returnFrameRef.current !== null) cancelAnimationFrame(returnFrameRef.current);
    returnFrameRef.current = requestAnimationFrame(() => {
      returnFrameRef.current = null;
      void listRef.current?.scrollToEnd({ animated: false });
    });
  };
  const returnLanding = useThreadFeedReturnLanding({
    tail: threadFeedTailSignature(props.feed),
    catchingUp: props.catchingUp ?? false,
    jumping: !!jumpToMessageId,
    landAtLatest,
  });
  // oxlint-disable-next-line goat/react-effect-budget -- Cancels a pending return scroll and its follow hold when the feed unmounts.
  useEffect(
    () => () => {
      if (returnFrameRef.current !== null) cancelAnimationFrame(returnFrameRef.current);
      if (returnHoldTimerRef.current !== null) clearTimeout(returnHoldTimerRef.current);
    },
    [],
  );
  const handleScrollBeginDrag = () => {
    clearUserScrollSettle();
    returnLanding.cancel();
    releaseReturnHold();
    historyAndEndPin.onUserScrollBegin();
    userScrollSessionRef.current = true;
    setLandedListKey(listMountKey);
    cancelReflow();
    // Pause before the first scroll event. Otherwise a stream update can run
    // maintainScrollAtEnd between touch-down and the drag leaving its threshold.
    transitionEndFollow({ type: "user-scroll-begin" });
  };
  const finishUserScroll = (releaseIsAtEnd?: boolean) => {
    clearUserScrollSettle();
    const userScrollSessionActive = userScrollSessionRef.current;
    userScrollSessionRef.current = false;
    transitionEndFollow({
      type: "user-scroll-end",
      // Without momentum, retain release position; stream growth during detection must not disable follow.
      isAtEnd: releaseIsAtEnd ?? listRef.current?.getState().isAtEnd ?? false,
      userScrollSessionActive,
    });
  };
  // Zero release velocity may still produce momentum; wait for native detection before ending the session.
  const handleScrollEndDrag = () => {
    clearUserScrollSettle();
    const releaseIsAtEnd = listRef.current?.getState().isAtEnd ?? false;
    userScrollSettleTimerRef.current = setTimeout(() => finishUserScroll(releaseIsAtEnd), 160);
  };
  const handleMomentumScrollBegin = () => {
    if (userScrollSessionRef.current) {
      clearUserScrollSettle();
    }
  };
  const handleMomentumScrollEnd = () => {
    finishUserScroll();
  };
  return {
    returnFollowsEnd,
    returnHoldTimerRef,
    holdReturnEnd,
    releaseReturnHold,
    returnLanding,
    handleScrollBeginDrag,
    handleScrollEndDrag,
    handleMomentumScrollBegin,
    handleMomentumScrollEnd,
  };
}
