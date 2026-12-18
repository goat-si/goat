import type { LegendListRef } from "@legendapp/list/react-native";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import { Animated, Easing } from "react-native";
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

type DisclosureDriver =
  | { readonly mode: "entering"; readonly value: Animated.Value }
  | { readonly mode: "offset"; readonly value: Animated.Value };

export function DisclosureRow(props: {
  itemKey: string;
  index: number;
  layout: DisclosureLayout | null;
  children: ReactNode;
}) {
  const { itemKey, index, layout } = props;
  const previous = layout?.positions.get(itemKey);
  const entering = layout !== null && previous === undefined;
  const shifting = layout !== null && previous !== undefined && previous > 0;
  const mode: "entering" | "offset" | null = entering ? "entering" : shifting ? "offset" : null;

  const subscribe = useCallback(
    (notify: () => void) => {
      if (!shifting || !layout || layout.playing) return unsubscribeNothing;
      return layout.list.getState().listenToPosition(itemKey, notify);
    },
    [itemKey, layout, shifting],
  );
  const getOffset = () => {
    if (!shifting || !layout || layout.playing || previous === undefined) return 0;
    const state = layout.list.getState();
    const position = state.positionAtIndex(index);
    const anchor = state.positionAtIndex(layout.anchorIndex);
    return position === undefined || anchor === undefined ? 0 : previous - (position - anchor);
  };
  const offset = useSyncExternalStore(subscribe, getOffset, getOffset);

  // Lazily allocate a native-driven Animated.Value only while a row actually animates,
  // while keeping a single Animated.View wrapper identity across idle -> preparing -> playing -> settled
  // so descendant trees (WebViews, markdown blocks, local disclosure state) never remount.
  const [driver, setDriver] = useState<DisclosureDriver | null>(null);
  if (mode === null && driver !== null) {
    setDriver(null);
  } else if (mode !== null && (driver === null || driver.mode !== mode)) {
    setDriver({ mode, value: new Animated.Value(mode === "entering" ? 0 : offset) });
  }

  const playing = layout?.playing === true;
  useLayoutEffect(() => {
    if (driver?.mode === "offset" && !playing) {
      driver.value.setValue(offset);
    }
  }, [driver, offset, playing]);

  useEffect(() => {
    if (!driver || !playing) return;
    const animation =
      driver.mode === "entering"
        ? Animated.timing(driver.value, {
            toValue: 1,
            duration: DISCLOSURE_DETAIL_FADE_MS,
            delay: DISCLOSURE_DETAIL_DELAY_MS,
            easing: Easing.out(Easing.ease),
            useNativeDriver: true,
          })
        : Animated.timing(driver.value, {
            toValue: 0,
            duration: THREAD_DISCLOSURE_TRANSITION_MS,
            easing: Easing.out(Easing.ease),
            useNativeDriver: true,
          });
    animation.start();
    return () => {
      animation.stop();
    };
  }, [driver, playing]);

  const activeStyle =
    driver === null
      ? undefined
      : driver.mode === "entering"
        ? { opacity: driver.value }
        : { transform: [{ translateY: driver.value }] };

  return (
    <Animated.View collapsable={driver !== null ? false : undefined} style={activeStyle}>
      {props.children}
    </Animated.View>
  );
}
