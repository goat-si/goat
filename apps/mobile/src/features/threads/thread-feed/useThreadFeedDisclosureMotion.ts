import { useThreadFeedHistoryAndEndPin } from "../useThreadFeedHistoryAndEndPin";
import type { LegendListRef } from "@legendapp/list/react-native";
import { useRef, type ComponentRef, type RefObject } from "react";
import { View } from "react-native";
import type { ThreadFeedLiveFollowEvent } from "../thread-feed-live-follow";
import type { ThreadFeedRow } from "../pending-thread-feed";
import {
  DISCLOSURE_DETAIL_DELAY_MS,
  DISCLOSURE_DETAIL_FADE_MS,
  type DisclosureLayout,
} from "./DisclosureRow";

/**
 * A disclosure toggle resizes rows under the reader: pause end maintenance until layout settles,
 * keep the toggled row in place, and slide the rows around it into their new positions.
 */
export function useThreadFeedDisclosureMotion(input: {
  readonly listRef: RefObject<LegendListRef | null>;
  readonly userScrollSessionRef: RefObject<boolean>;
  readonly headerEndRef: RefObject<ComponentRef<typeof View> | null>;
  readonly historyAndEndPin: ReturnType<typeof useThreadFeedHistoryAndEndPin>;
  readonly transitionEndFollow: (event: ThreadFeedLiveFollowEvent) => void;
  readonly cancelReflow: () => void;
  readonly reduceMotion: boolean;
  readonly presentedFeed: ReadonlyArray<ThreadFeedRow>;
  readonly disclosureTopSpace: number;
  readonly lastFeedId: string | undefined;
  readonly setDisclosureToggleSettling: (settling: boolean) => void;
  readonly setDisclosureLayout: (layout: DisclosureLayout | null) => void;
  readonly setDisclosureGap: (gap: { space: number; tail: string | undefined }) => void;
}) {
  const {
    listRef,
    userScrollSessionRef,
    headerEndRef,
    historyAndEndPin,
    transitionEndFollow,
    cancelReflow,
    reduceMotion,
    presentedFeed,
    disclosureTopSpace,
    lastFeedId,
    setDisclosureToggleSettling,
    setDisclosureLayout,
    setDisclosureGap,
  } = input;
  const disclosureSettleFrameRef = useRef<number | null>(null);
  const disclosureSettleSecondFrameRef = useRef<number | null>(null);
  const disclosureAnchorKeyRef = useRef<string | null>(null);
  const disclosureMotionRef = useRef<DisclosureLayout | null>(null);
  const disclosureMotionTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const settleDisclosureAfterLayout = () => {
    if (disclosureSettleFrameRef.current !== null) {
      cancelAnimationFrame(disclosureSettleFrameRef.current);
    }
    if (disclosureSettleSecondFrameRef.current !== null) {
      cancelAnimationFrame(disclosureSettleSecondFrameRef.current);
    }
    disclosureSettleFrameRef.current = requestAnimationFrame(() => {
      disclosureSettleSecondFrameRef.current = requestAnimationFrame(() => {
        const listState = listRef.current?.getState();
        if (listState) {
          transitionEndFollow({
            type: "disclosure-settled",
            isAtEnd: listState.isAtEnd,
            userScrollSessionActive: userScrollSessionRef.current,
          });
        }
        disclosureAnchorKeyRef.current = null;
        historyAndEndPin.onDisclosureSettlingChange(false);
        setDisclosureToggleSettling(false);
        const motion = disclosureMotionRef.current;
        if (motion && !motion.playing) {
          const playing = { ...motion, playing: true };
          disclosureMotionRef.current = playing;
          setDisclosureLayout(playing);
          disclosureMotionTimer.current = setTimeout(
            () => {
              disclosureMotionRef.current = null;
              setDisclosureLayout(null);
              disclosureMotionTimer.current = null;
            },
            DISCLOSURE_DETAIL_DELAY_MS + DISCLOSURE_DETAIL_FADE_MS + 16,
          );
        }
        disclosureSettleFrameRef.current = null;
        disclosureSettleSecondFrameRef.current = null;
      });
    });
  };

  // The quiet-frame countdown's first frame lands after the disclosure's commit.
  // Every measured item-size change restarts it, so end maintenance cannot
  // wake between the data mutation and LegendList's final layout correction.
  const suspendEndScrollMaintenanceForDisclosure = (anchorKey: string | null) => {
    historyAndEndPin.onDisclosureSettlingChange(true);
    cancelReflow();
    const list = listRef.current;
    if (list && anchorKey && !reduceMotion) {
      const state = list.getState();
      const anchorIndex = state.indexByKey(anchorKey);
      if (anchorIndex !== undefined) {
        const anchor = state.positionAtIndex(anchorIndex);
        const anchorTop = state.elementAtIndex(anchorIndex)?.getBoundingClientRect().top;
        const positions = new Map<string, number>();
        for (let i = state.startBuffered; i <= state.endBuffered; i++) {
          const item = presentedFeed[i];
          if (!item) continue;
          const displayed =
            disclosureMotionRef.current &&
            state.elementAtIndex(i)?.firstElementChild?.getBoundingClientRect().top;
          positions.set(
            item.id,
            displayed != null && anchorTop !== undefined
              ? displayed - anchorTop
              : state.positionAtIndex(i) - anchor,
          );
        }
        const motion = {
          positions,
          anchorIndex,
          list,
          playing: false,
        };
        if (disclosureMotionTimer.current !== null) clearTimeout(disclosureMotionTimer.current);
        disclosureMotionRef.current = motion;
        setDisclosureLayout(motion);
      }
    }
    // Keep a short feed's bottom-alignment gap through collapse too; replacing it mid-frame moves the tap target.
    const first = list?.getState().elementAtIndex(0);
    if (first && headerEndRef.current) {
      const gap =
        first.getBoundingClientRect().top - headerEndRef.current.getBoundingClientRect().bottom;
      if (gap > 1) setDisclosureGap({ space: disclosureTopSpace + gap, tail: lastFeedId });
    }
    disclosureAnchorKeyRef.current = anchorKey;
    setDisclosureToggleSettling(true);
    settleDisclosureAfterLayout();
  };
  return {
    disclosureAnchorKeyRef,
    disclosureMotionTimer,
    disclosureSettleFrameRef,
    disclosureSettleSecondFrameRef,
    settleDisclosureAfterLayout,
    suspendEndScrollMaintenanceForDisclosure,
  };
}
