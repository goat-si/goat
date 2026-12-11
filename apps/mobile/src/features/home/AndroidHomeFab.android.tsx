import { useCallback, useRef, useState, type ComponentProps } from "react";
import {
  useWindowDimensions,
  View,
  type NativeScrollEvent,
  type NativeSyntheticEvent,
} from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { NewThreadButton } from "../../components/NewThreadButton";
import {
  androidHomeFabPosition,
  type AndroidHomeFabLayout as SharedAndroidHomeFabLayout,
} from "./AndroidHomeFab.shared";
import { useWorkspaceState } from "../../state/workspace";
import { FabScrollContext } from "./FabScrollContext";
import { updateFabScroll } from "./fab-scroll";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";

export function AndroidHomeFabLayout(props: ComponentProps<typeof SharedAndroidHomeFabLayout>) {
  const insets = useSafeAreaInsets();
  const { appearance } = useAppearancePreferences();
  const { fontScale } = useWindowDimensions();
  const [layoutWidth, setLayoutWidth] = useState<number | null>(null);
  const { state } = useWorkspaceState();
  const [expanded, setExpanded] = useState(true);
  const scrollState = useRef({ anchor: 0, expanded: true });
  const onScroll = useCallback((event: NativeSyntheticEvent<NativeScrollEvent>) => {
    const { contentOffset, contentSize, layoutMeasurement } = event.nativeEvent;
    const next = updateFabScroll(
      scrollState.current,
      contentOffset.y,
      contentSize.height - layoutMeasurement.height,
    );
    if (next.expanded !== scrollState.current.expanded) setExpanded(next.expanded);
    scrollState.current = next;
  }, []);

  // Keep the FAB mounted across pane width changes; clear the cached expanded width only when font/scale or layout bucket shifts.
  // The split-view sidebar has no FAB: the navigation rail carries New thread. On phones it
  // keeps Material's 16dp corner margin; the bottom bar already consumes the gesture inset.
  const fabEnabled = !props.disabled && !props.sidebar && state.hasConnections;
  const resetKey = `${appearance.baseFontSize}:${fontScale}:${layoutWidth === null ? "init" : Math.round(layoutWidth / 32)}`;
  return (
    <View
      className="flex-1"
      onLayout={
        fabEnabled
          ? (event) => {
              const nextWidth = Math.round(event.nativeEvent.layout.width);
              setLayoutWidth((previous) => (previous === nextWidth ? previous : nextWidth));
            }
          : undefined
      }
    >
      <FabScrollContext value={onScroll}>{props.children}</FabScrollContext>
      {fabEnabled && layoutWidth !== null ? (
        <NewThreadButton
          extended
          expanded={expanded}
          widthResetKey={resetKey}
          onPress={props.onStartNewTask}
          className="absolute"
          style={androidHomeFabPosition(insets.bottom, props.sidebar)}
        />
      ) : null}
    </View>
  );
}
