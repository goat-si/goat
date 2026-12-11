import { useEffect, useRef } from "react";
import { Platform } from "react-native";
import { useKeyboardState } from "react-native-keyboard-controller";
import {
  runOnJS,
  useAnimatedStyle,
  useDerivedValue,
  useSharedValue,
  withTiming,
} from "react-native-reanimated";
import { WORKSPACE_PANE_TIMING } from "./workspace-pane-animation";

export function AndroidSplitKeyboardObserver(props: {
  readonly onChange: (visible: boolean) => void;
}) {
  const visible = useKeyboardState((state) => state.isVisible && state.height > 0);
  // oxlint-disable-next-line goat/react-effect-budget -- Syncs external keyboard visibility into split-view sidebar collapse only while an Android split composer is editing.
  useEffect(() => {
    props.onChange(visible);
    return () => props.onChange(false);
  }, [props.onChange, visible]);
  return null;
}

export function useWorkspacePaneAnimations(params: {
  readonly nativeWorkspace: boolean;
  readonly usesSplitView: boolean;
  readonly navigationRailWidth: number;
  readonly primarySidebarVisible: boolean;
  readonly listPaneWidth: number | null;
  readonly listPaneGap: number | null | undefined;
  readonly listPaneFloor: number;
  readonly listPaneCeiling: number;
  readonly listPaneRevision: number;
  readonly settleListPane: (revision: number) => void;
  readonly viewportWidth: number;
  readonly workspacePage: boolean;
  readonly inspectorColumnTargetWidth: number;
}) {
  const {
    nativeWorkspace,
    usesSplitView,
    navigationRailWidth,
    primarySidebarVisible,
    listPaneWidth,
    listPaneGap,
    listPaneFloor,
    listPaneCeiling,
    listPaneRevision,
    settleListPane,
    viewportWidth,
    workspacePage,
    inspectorColumnTargetWidth,
  } = params;

  const gap = listPaneGap ?? 0;
  const renderedSidebarWidth = useSharedValue(
    primarySidebarVisible ? (listPaneWidth ?? 0) + gap : 0,
  );
  const renderedRailWidth = useSharedValue(navigationRailWidth);
  const leavingWorkspacePage = useRef(false);
  const prevViewportSnap = useRef({ usesSplitView, viewportWidth });

  // oxlint-disable-next-line goat/react-effect-budget -- Drives Reanimated shared-value pane width transitions and snaps on foldable display jumps.
  useEffect(() => {
    if (nativeWorkspace) return;
    const prev = prevViewportSnap.current;
    const viewportJump =
      prev.usesSplitView !== usesSplitView ||
      Math.abs(prev.viewportWidth - viewportWidth) > 100;
    prevViewportSnap.current = { usesSplitView, viewportWidth };
    renderedRailWidth.set(
      withTiming(navigationRailWidth, viewportJump ? { duration: 0 } : WORKSPACE_PANE_TIMING),
    );
    // A workspace page hides the sidebar through React instead, in the same commit that mounts
    // the page. Animating it here would hide it a few frames before the page appears.
    if (workspacePage) {
      leavingWorkspacePage.current = true;
      return;
    }
    const snap = leavingWorkspacePage.current || viewportJump;
    leavingWorkspacePage.current = false;
    const targetWidth = primarySidebarVisible ? (listPaneWidth ?? 0) + gap : 0;
    // The content beside it already took its final width when the page closed or display folded/unfolded.
    renderedSidebarWidth.set(
      withTiming(targetWidth, snap ? { duration: 0 } : WORKSPACE_PANE_TIMING, (finished) => {
        if (finished && Platform.OS === "android") runOnJS(settleListPane)(listPaneRevision);
      }),
    );
  }, [
    nativeWorkspace,
    navigationRailWidth,
    usesSplitView,
    listPaneWidth,
    gap,
    primarySidebarVisible,
    renderedSidebarWidth,
    renderedRailWidth,
    settleListPane,
    listPaneRevision,
    viewportWidth,
    workspacePage,
  ]);

  const railAnimatedStyle = useAnimatedStyle(() => ({ width: renderedRailWidth.value }));
  // Showing or hiding the sidebar clips a fixed-width list. A hinge resize instead tracks the
  // animated edge, so the header actions slide with it rather than jumping or being covered.
  const listPaneAnimatedStyle = useAnimatedStyle(() => ({
    width: Math.min(listPaneCeiling, Math.max(listPaneFloor, renderedSidebarWidth.value - gap)),
  }));
  const sidebarAnimatedStyle = useAnimatedStyle(() => ({
    // Fading a UIKit glass ancestor can leave remounted header effects missing.
    opacity: Platform.OS === "ios" ? 1 : Math.min(1, renderedSidebarWidth.value / 80),
    width: renderedSidebarWidth.value,
  }));

  // Clip the navigator at its settled width so native headers and markdown reflow only once per pane toggle.
  const renderedInspectorWidth = useSharedValue(inspectorColumnTargetWidth);
  const renderedContentWidth = useDerivedValue(() =>
    Math.max(
      0,
      viewportWidth -
        renderedRailWidth.value -
        (workspacePage ? 0 : renderedSidebarWidth.value) -
        renderedInspectorWidth.value,
    ),
  );

  return {
    railAnimatedStyle,
    listPaneAnimatedStyle,
    sidebarAnimatedStyle,
    renderedInspectorWidth,
    renderedContentWidth,
  };
}
