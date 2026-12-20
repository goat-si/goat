import { useNavigation } from "@react-navigation/native";
import { useRef } from "react";
import { Keyboard, Platform, View, type TextInputInstance } from "react-native";

import { CompactBrandTitle } from "../../components/CompactBrandTitle";
import { useSafeGT } from "../../i18n/safeGT";
import { dismissAndroidKeyboard, isAndroidKeyboardVisible } from "../../lib/android-keyboard-back";
import { useHardwareBack } from "../../lib/backHandler";
import { WorkspaceConnectionTitle } from "../home/WorkspaceConnectionTitle";
import { useHardwareKeyboardCommand } from "../keyboard/hardwareKeyboardCommands";
import { openSettings } from "../settings/settings-navigation";
import { WorkspaceSearchField } from "./WorkspaceSearchField";
import { useWorkspaceTabs } from "./WorkspaceTabsContext";
import { setThreadsTabFilter } from "./threadsTabFilter";
import { androidInlineSearchBackAction } from "./workspace-tabs-state";
import {
  WORKSPACE_TAB_HEADER,
  WorkspaceTabHeader,
  WorkspaceTabHeaderButton,
} from "./WorkspaceTabHeader";

/**
 * GOAT 1's Threads title: the GOAT brand with the quiet connection pill beside it
 * (v1 apps/mobile/src/features/workspace/WorkspaceRootScreen.tsx:53-73 at aff016ec448).
 */
export function ThreadsTabTitle() {
  const gt = useSafeGT();
  const navigation = useNavigation();
  return (
    <WorkspaceConnectionTitle
      brand={<CompactBrandTitle accessibilityLabel={gt("GOAT, {tab}", { tab: gt("Threads") })} />}
      onPress={() => openSettings(navigation, "SettingsEnvironments")}
    />
  );
}

/**
 * The phone's Threads tab header. Search opens a field under the top row and filters through the
 * workspace's Threads search state, as the native header's search bar does elsewhere.
 */
export function ThreadsTabHeader(props: { readonly onOpenAccountMenu: () => void }) {
  const gt = useSafeGT();
  const workspace = useWorkspaceTabs()!;
  const input = useRef<TextInputInstance>(null);
  const tab = workspace.state.tabs.threads;
  const searching = tab.searchMode !== "resting";
  const openSearch = () => {
    // A retained tab slot stays mounted while another tab is shown.
    if (!workspace.isTabActive("threads")) return false;
    if (searching) {
      input.current?.focus();
      return true;
    }
    setThreadsTabFilter("all");
    workspace.dispatch({
      type: "scroll",
      tab: "threads",
      offset: workspace.getScrollOffset("threads"),
    });
    workspace.dispatch({ type: "search", tab: "threads" });
    return true;
  };
  const cancelSearch = () => {
    Keyboard.dismiss();
    workspace.recordScrollOffset("threads", tab.searchEntryOffset);
    workspace.dispatch({ type: "cancel", tab: "threads" });
  };
  useHardwareKeyboardCommand("focusSearch", openSearch);
  useHardwareBack(Platform.OS === "android" && searching, () => {
    const action = androidInlineSearchBackAction({
      platform: Platform.OS,
      searchOpen: searching,
      keyboardVisible: isAndroidKeyboardVisible(),
    });
    if (action === "ignore") return false;
    if (action === "dismiss-keyboard") dismissAndroidKeyboard();
    else cancelSearch();
    return true;
  });
  return (
    <WorkspaceTabHeader
      onOpenAccountMenu={props.onOpenAccountMenu}
      title={<ThreadsTabTitle />}
      trailing={
        <WorkspaceTabHeaderButton
          accessibilityLabel={searching ? gt("Cancel search") : gt("Search threads")}
          icon={searching ? "xmark" : "magnifyingglass"}
          onPress={searching ? cancelSearch : openSearch}
        />
      }
    >
      {searching ? (
        // A row, as in the bottom toolbar: the field's flex-1 fills the width and keeps its own
        // height. In a column that sizes to its content, flex-1 gives it a zero basis and only its
        // borders were drawn (owner report 2026-12-04, TestFlight 29938977).
        <View
          style={{
            flexDirection: "row",
            paddingHorizontal: WORKSPACE_TAB_HEADER.edge,
            paddingBottom: 8,
          }}
        >
          <WorkspaceSearchField
            ref={input}
            tab="threads"
            query={tab.query}
            autoFocus={tab.searchMode === "active"}
            onChangeQuery={(query) => workspace.dispatch({ type: "query", query, tab: "threads" })}
            onFocus={() => workspace.dispatch({ type: "search", tab: "threads" })}
            onBlur={() => workspace.dispatch({ type: "expand", tab: "threads" })}
            onClear={() => {
              workspace.dispatch({ type: "query", query: "", tab: "threads" });
              input.current?.focus();
            }}
          />
        </View>
      ) : null}
    </WorkspaceTabHeader>
  );
}
