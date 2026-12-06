import { useFocusEffect } from "@react-navigation/native";
import { useCallback, useEffect, useEffectEvent, useRef, useState } from "react";
import {
  BackHandler,
  Keyboard,
  Platform,
  Pressable,
  View,
  useWindowDimensions,
  type TextInputInstance,
} from "react-native";
import { KeyboardStickyView, useKeyboardState } from "react-native-keyboard-controller";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { GlassSurface } from "../../components/ui/GlassSurface";
import { useHardwareKeyboardCommand } from "../keyboard/hardwareKeyboardCommands";
import { WorkspaceDock } from "./WorkspaceDock";
import { WorkspaceSearchField } from "./WorkspaceSearchField";
import { useWorkspaceTabs } from "./WorkspaceTabsContext";
import { WORKSPACE_TOOLBAR, type WorkspaceTab } from "./workspace-tabs-state";

const TAB_ICONS: Record<WorkspaceTab, AppSymbolName> = {
  bots: "bubble.left.and.bubble.right",
  threads: "text.alignleft",
  inbox: "tray",
  library: "square.grid.2x2",
};

function tabLabel(id: WorkspaceTab, gt: SafeGTFn): string {
  switch (id) {
    case "bots":
      return gt("Bots");
    case "threads":
      return gt("Threads");
    case "inbox":
      return gt("Inbox");
    case "library":
      return gt("Library");
  }
}

function ToolbarButton(props: {
  label: string;
  icon: AppSymbolName;
  onPress: () => void;
  size?: number;
}) {
  const size = props.size ?? WORKSPACE_TOOLBAR.height;
  return (
    <GlassSurface style={{ width: size, height: size, borderRadius: size / 2 }}>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={props.label}
        onPress={props.onPress}
        className="flex-1 items-center justify-center"
      >
        <SymbolView name={props.icon} size={22} tintColorClassName="accent-icon" />
      </Pressable>
    </GlassSurface>
  );
}

export function WorkspaceToolbar(props: {
  readonly sidebar?: boolean;
  readonly onNewTask: () => void;
}) {
  const gt = useSafeGT();
  const workspace = useWorkspaceTabs();
  const input = useRef<TextInputInstance>(null);
  const [focusRequest, setFocusRequest] = useState(0);
  const insets = useSafeAreaInsets();
  const { width } = useWindowDimensions();
  const edge = width < 360 ? 12 : WORKSPACE_TOOLBAR.edge;
  const gap = width < 360 ? 6 : WORKSPACE_TOOLBAR.gap;
  const keyboardVisible = useKeyboardState((state) => state.isVisible);
  const focusSearch = useCallback(() => {
    if (!workspace) return false;
    const tab = workspace.state.selectedTab;
    if (tab !== "threads" && tab !== "bots" && tab !== "library") return false;
    workspace.dispatch({ type: "scroll", tab, offset: workspace.getScrollOffset(tab) });
    workspace.dispatch({ type: "search" });
    setFocusRequest((request) => request + 1);
    return true;
  }, [workspace]);
  useHardwareKeyboardCommand("focusSearch", focusSearch);
  useFocusEffect(useCallback(() => () => Keyboard.dismiss(), []));
  const cancelSearch = useCallback(() => {
    Keyboard.dismiss();
    if (workspace)
      workspace.recordScrollOffset(
        workspace.state.selectedTab,
        workspace.state.tabs[workspace.state.selectedTab].searchEntryOffset,
      );
    workspace?.dispatch({ type: "cancel" });
  }, [workspace]);
  const handleBack = useEffectEvent(() => {
    if (!workspace || workspace.state.tabs[workspace.state.selectedTab].searchMode === "resting")
      return false;
    if (keyboardVisible) Keyboard.dismiss();
    else cancelSearch();
    return true;
  });
  useEffect(() => {
    if (Platform.OS !== "android") return;
    const subscription = BackHandler.addEventListener("hardwareBackPress", handleBack);
    return () => subscription.remove();
  }, []);
  useEffect(() => {
    if (focusRequest > 0) input.current?.focus();
  }, [focusRequest]);
  if (!workspace) return null;
  const { state, dispatch } = workspace;
  const tab = state.tabs[state.selectedTab];
  const activeTabIcon = TAB_ICONS[state.selectedTab];
  const activeTabLabel = tabLabel(state.selectedTab, gt);
  const searching = tab.searchMode !== "resting";
  const expanded = tab.searchMode === "expanded" && !keyboardVisible;
  const showNavigation = !searching || expanded;
  const bottom = Math.max(insets.bottom, 12);

  return (
    <KeyboardStickyView
      pointerEvents="box-none"
      className="absolute inset-x-0 bottom-0"
      offset={{ closed: 0, opened: bottom - 8 }}
    >
      <View
        pointerEvents="box-none"
        style={{ paddingHorizontal: edge, paddingBottom: bottom, gap: 10 }}
      >
        {searching ? (
          <View className="flex-row items-center" style={{ gap }}>
            {!keyboardVisible && !expanded ? (
              <ToolbarButton
                label={gt("Show tabs, {tab} selected", { tab: activeTabLabel })}
                icon={activeTabIcon}
                size={48}
                onPress={() => dispatch({ type: "expand" })}
              />
            ) : null}
            <WorkspaceSearchField
              ref={input}
              tab={state.selectedTab}
              query={tab.query}
              onChangeQuery={(query) => dispatch({ type: "query", query })}
              onFocus={() => dispatch({ type: "search" })}
              onClear={() => {
                dispatch({ type: "query", query: "" });
                focusSearch();
              }}
            />
            <ToolbarButton
              label={gt("Cancel search")}
              icon="xmark"
              size={48}
              onPress={cancelSearch}
            />
          </View>
        ) : null}
        {showNavigation ? <WorkspaceDock onNewTask={props.onNewTask} /> : null}
      </View>
    </KeyboardStickyView>
  );
}
