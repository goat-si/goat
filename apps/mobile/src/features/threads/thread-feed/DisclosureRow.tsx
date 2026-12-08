import type { LegendListRef } from "@legendapp/list/react-native";
import { useCallback, useSyncExternalStore, type ReactNode } from "react";
import Animated from "react-native-reanimated";
import { THREAD_DISCLOSURE_TRANSITION_MS } from "../thread-work-log";

export type DisclosureLayout = {
  positions: ReadonlyMap<string, number>;
  anchorIndex: number;
  list: LegendListRef;
  playing: boolean;
};
export const DISCLOSURE_DETAIL_DELAY_MS = 135;
export const DISCLOSURE_DETAIL_FADE_MS = 70;
const unsubscribeNothing = () => {};

export function DisclosureRow(props: {
  itemKey: string;
  index: number;
  layout: DisclosureLayout | null;
  children: ReactNode;
}) {
  const { itemKey, layout } = props;
  const previous = layout?.positions.get(itemKey);
  const subscribe = useCallback(
    (notify: () => void) => {
      if (!layout || layout.playing || previous === undefined || previous <= 0)
        return unsubscribeNothing;
      return layout.list.getState().listenToPosition(itemKey, notify);
    },
    [itemKey, layout, previous],
  );
  const getOffset = () => {
    if (!layout || layout.playing || previous === undefined || previous <= 0) return 0;
    const state = layout.list.getState();
    const position = state.positionAtIndex(props.index);
    const anchor = state.positionAtIndex(layout.anchorIndex);
    return position === undefined || anchor === undefined ? 0 : previous - (position - anchor);
  };
  const offset = useSyncExternalStore(subscribe, getOffset, getOffset);
  const entering = !!layout && previous === undefined;
  return (
    <Animated.View
      collapsable={false}
      style={
        layout
          ? {
              opacity: entering && !layout.playing ? 0 : 1,
              transform: [{ translateY: offset }],
              transitionProperty: layout?.playing ? (entering ? "opacity" : "transform") : "none",
              transitionDuration: entering
                ? DISCLOSURE_DETAIL_FADE_MS
                : THREAD_DISCLOSURE_TRANSITION_MS,
              transitionDelay: entering ? DISCLOSURE_DETAIL_DELAY_MS : 0,
              transitionTimingFunction: "ease-out",
            }
          : undefined
      }
    >
      {props.children}
    </Animated.View>
  );
}
