import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { useActiveNewTask } from "../../state/active-new-task";
import { Toolbar } from "../../components/ui/Toolbar";
import {
  useFocusEffect,
  useIsFocused,
  useNavigation,
  useNavigationState,
} from "@react-navigation/native";
import { use, useCallback, useEffect, useRef } from "react";
import { Platform } from "react-native";
import { isDuoDevice } from "../../lib/device-type";
import { useDeviceType } from "../../native/native-layout-metrics";
import type { SearchBarCommands } from "react-native-screens";

import { NATIVE_LIQUID_GLASS_SUPPORTED } from "../../native/native-glass";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import {
  NativePrimaryColumnContext,
  NativeWorkspaceTabActivityContext,
} from "../../native/v5-workspace-context";
import { useHardwareKeyboardCommand } from "../keyboard/hardwareKeyboardCommands";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";
import { useWorkspaceTabs } from "./WorkspaceTabsContext";
import { shouldRestoreNativeSearch } from "./workspace-tabs-state";
import { useCompactWorkspaceTabs, useSidebarWorkspaceTabs } from "./useSystemWorkspaceTabBar";
import { WorkspaceTabToolbarButtons } from "./WorkspaceSectionToolbar";

function searchLabelForTab(tab: "bots" | "threads" | "inbox" | "library" | "pullRequests" | "settings", gt: SafeGTFn): string {
  switch (tab) {
    case "bots":
      return gt("Search bots");
    case "threads":
      return gt("Search threads");
    case "inbox":
      return gt("Search inbox");
    case "library":
      return gt("Search library");
    case "pullRequests":
      return gt("Search pull requests");
    case "settings":
      return gt("Search settings");
  }
}

export function WorkspaceToolbar(props: {
  readonly onNewTask: () => void;
  readonly sidebar?: boolean;
}) {
  const gt = useSafeGT();
  const workspace = useWorkspaceTabs()!;
  const activeNewTask = useActiveNewTask();
  const deviceType = useDeviceType();
  const sidebarTabs = useSidebarWorkspaceTabs();
  const compactTabs = useCompactWorkspaceTabs();
  const duoSearch = NATIVE_LIQUID_GLASS_SUPPORTED && isDuoDevice(deviceType);
  const bottomSearch = duoSearch && sidebarTabs !== "picker";
  // On the Duo, compose belongs to the threads tab, in the detail column's bar when unfolded.
  const nativeToolbarCompose =
    Platform.OS === "ios" &&
    deviceType === "duo-folded" &&
    !workspace.settingsOpen &&
    workspace.state.selectedTab === "threads" &&
    activeNewTask === null;
  const tabActive = use(NativeWorkspaceTabActivityContext)?.active ?? true;
  const focused = useIsFocused();
  const navigation = useNavigation();
  const { panes, togglePrimarySidebar } = useAdaptiveWorkspaceLayout();
  const searchRef = useRef<SearchBarCommands>(null);
  // The Settings list takes the selected tab's place, so search follows it.
  const selectedTab = workspace.settingsOpen ? "settings" : workspace.state.selectedTab;
  const tab = workspace.state.tabs[selectedTab];
  const searchLabel = searchLabelForTab(selectedTab, gt);
  const { isTabActive: isListTabActive } = workspace;
  const isTabActive = useCallback(
    // A retained tab slot stays mounted while another is shown.
    (tab: typeof selectedTab) => (tab === "settings" ? tabActive : isListTabActive(tab)),
    [tabActive, isListTabActive],
  );
  const foldedSearch = deviceType === "duo-folded";
  const primaryColumn = use(NativePrimaryColumnContext);
  // UIKit hosts integrated search outside the sidebar's sliding content.
  // Mount it after native appearance so it cannot precede the pane's reveal.
  const searchVisible = foldedSearch
    ? tab.searchMode !== "resting"
    : deviceType !== "duo-unfolded" || primaryColumn?.presented !== false;
  const enterSearch = useCallback(() => {
    workspace.dispatch({
      type: "scroll",
      tab: selectedTab,
      offset: workspace.getScrollOffset(selectedTab),
    });
    workspace.dispatch({ type: "search", tab: selectedTab });
    if (props.sidebar && !panes.primarySidebarVisible) togglePrimarySidebar();
  }, [workspace, selectedTab, props.sidebar, panes.primarySidebarVisible, togglePrimarySidebar]);
  const focusSearch = useCallback(() => {
    if (!isTabActive(selectedTab)) return false;
    if (duoSearch || !NATIVE_LIQUID_GLASS_SUPPORTED) enterSearch();
    searchRef.current?.focus();
    return true;
  }, [isTabActive, selectedTab, enterSearch, duoSearch]);
  const cancelSearch = useCallback(() => {
    workspace.recordScrollOffset(selectedTab, tab.searchEntryOffset);
    workspace.dispatch({ type: "cancel", tab: selectedTab });
  }, [workspace, selectedTab, tab.searchEntryOffset]);
  const searchFocused = useCallback(() => {
    if (tab.searchMode === "resting") return enterSearch();
    // The integrated X can empty the field without a change event; show the query still filtering.
    if (tab.searchMode === "expanded") searchRef.current?.setText(tab.query);
    workspace.dispatch({ type: "search", tab: selectedTab });
  }, [tab.searchMode, tab.query, enterSearch, workspace, selectedTab]);
  // RNSSearchBar reports UIKit's own dismissal, such as integrated search's X, as onClose.
  // Screens' programmatic dismissals on navigation never call it. A presented sidebar stays
  // visible while its detail owns navigation focus.
  const searchClosed = () => {
    // Settings opens as a route above the workspace's Home route; its list is on top until a page opens.
    const settingsOnTop =
      selectedTab === "settings" && navigation.getState()?.routes.at(-1)?.name === "Settings";
    const hostVisible =
      navigation.isFocused() || primaryColumn?.presented === true || settingsOnTop;
    // A retained slot's late close must not clear the query it keeps for its return.
    if (tab.searchMode === "resting" || !hostVisible || !tabActive || !isTabActive(selectedTab))
      return;
    searchRef.current?.clearText();
    cancelSearch();
  };
  useHardwareKeyboardCommand("focusSearch", focusSearch);
  // Home draws the Settings list under the `Settings` route, which holds navigation focus.
  const settingsListOnTop = useNavigationState(
    (state) => state.routes[state.index]?.name === "Settings",
  );
  // The sidebar remains visible while its detail owns navigation focus.
  const searchHostVisible = focused || settingsListOnTop || primaryColumn?.presented === true;
  const restoreSearchState = shouldRestoreNativeSearch(tab, duoSearch);
  const restoreSearch = useCallback(() => {
    // A search cancelled while its screen was covered leaves its text in the native field.
    if (tab.searchMode === "resting") searchRef.current?.setText("");
    if (searchHostVisible && searchVisible && isTabActive(selectedTab) && restoreSearchState) {
      searchRef.current?.setText(tab.query);
      // Integrated search collapses to its button when its screen reappears,
      // which would hide the query that still filters the list.
      if (NATIVE_LIQUID_GLASS_SUPPORTED) {
        searchRef.current?.setActive(true);
        if (tab.searchMode === "active") searchRef.current?.focus();
      }
    }
  }, [
    searchHostVisible,
    isTabActive,
    selectedTab,
    tab.searchMode,
    tab.query,
    searchVisible,
    restoreSearchState,
  ]);
  useFocusEffect(
    useCallback(() => {
      const frame = requestAnimationFrame(restoreSearch);
      return () => cancelAnimationFrame(frame);
    }, [restoreSearch]),
  );
  useEffect(() => {
    if (!tabActive) return;
    const frame = requestAnimationFrame(restoreSearch);
    return () => cancelAnimationFrame(frame);
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Moving the search bar to the bottom toolbar restores its focus and query.
  }, [restoreSearch, tabActive, bottomSearch]);
  const composeButton = nativeToolbarCompose ? (
    <Toolbar.Button
      identifier="workspace-compose"
      accessibilityLabel={gt("New chat")}
      icon="square.and.pencil"
      onPress={props.onNewTask}
      separateBackground
    />
  ) : null;
  const searchButton = foldedSearch ? (
    <Toolbar.Button
      identifier="workspace-search"
      accessibilityLabel={searchVisible ? gt("Close search") : searchLabel}
      icon={searchVisible ? "xmark" : "magnifyingglass"}
      onPress={searchVisible ? () => searchRef.current?.cancelSearch() : focusSearch}
      separateBackground
    />
  ) : null;
  return (
    <>
      <NativeStackScreenOptions
        optionsVersion={[selectedTab, tab.searchMode]}
        listeners={{ transitionEnd: restoreSearch }}
        options={{
          // Without Liquid Glass, Settings keeps its search field out instead of a search button,
          // which would take the header's trailing items from the scope filter.
          headerSearchBarOptions:
            (NATIVE_LIQUID_GLASS_SUPPORTED ||
              tab.searchMode !== "resting" ||
              workspace.settingsOpen) &&
            searchVisible
              ? {
                  ref: searchRef,
                  autoFocus: tab.searchMode === "active",
                  autoCapitalize: "none",
                  hideNavigationBar: false,
                  hideWhenScrolling: false,
                  obscureBackground: false,
                  placement: NATIVE_LIQUID_GLASS_SUPPORTED
                    ? bottomSearch
                      ? "integrated"
                      : "integratedButton"
                    : "stacked",
                  allowToolbarIntegration:
                    NATIVE_LIQUID_GLASS_SUPPORTED &&
                    deviceType !== "phone" &&
                    sidebarTabs !== "picker",
                  placeholder: searchLabel,
                  cancelButtonHidden: foldedSearch,
                  onFocus: searchFocused,
                  onBlur: () => workspace.dispatch({ type: "expand", tab: selectedTab }),
                  onClose: searchClosed,
                  onSearchButtonPress: () => searchRef.current?.blur(),
                  onChangeText: ({ nativeEvent }) =>
                    workspace.dispatch({
                      type: "query",
                      query: nativeEvent.text,
                      tab: selectedTab,
                    }),
                  onCancelButtonPress: cancelSearch,
                }
              : undefined,
        }}
      />
      {/* UIKit lays trailing items out from the edge inward. A trailing toolbar replaces the
          header's own items, so an empty one would hide the Settings scope filter. */}
      {workspace.settingsOpen && !foldedSearch ? null : (
        <Toolbar placement="right">
          {searchButton}
          {nativeToolbarCompose && foldedSearch ? <Toolbar.Spacer width={8} /> : null}
          {composeButton}
          {selectedTab !== "threads" ||
          isDuoDevice(deviceType) ||
          deviceType === "pad" ||
          sidebarTabs === "picker" ||
          compactTabs ? null : (
            <Toolbar.Button
              accessibilityLabel={gt("New chat")}
              icon="square.and.pencil"
              onPress={props.onNewTask}
            />
          )}
          {NATIVE_LIQUID_GLASS_SUPPORTED ? null : (
            <Toolbar.Button
              accessibilityLabel={searchLabel}
              icon="magnifyingglass"
              onPress={focusSearch}
            />
          )}
        </Toolbar>
      )}
      <Toolbar placement="bottom">
        {sidebarTabs === "toolbar" ? <WorkspaceTabToolbarButtons /> : null}
        {bottomSearch && searchVisible ? <Toolbar.SearchBarSlot /> : null}
      </Toolbar>
    </>
  );
}
