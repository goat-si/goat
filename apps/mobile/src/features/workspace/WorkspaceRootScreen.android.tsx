import { WorkspaceNoTabs } from "./WorkspaceNoTabs";
import { useEnabledNavigationTabs } from "./navigation-tabs";
import { NAVIGATION_TAB_ORDER } from "./navigation-tab-order";
import { WorkspaceExtraTab } from "./WorkspaceExtraTab";
import { useNavigation } from "@react-navigation/native";
import { useCallback, useEffect, useMemo, useState } from "react";
import { View } from "react-native";
import { parseWorkspaceTabLinkPath } from "../../lib/appLinking";
import { SafeAreaInsetsContext, useSafeAreaInsets } from "react-native-safe-area-context";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import { HomeRouteScreen } from "../home/HomeRouteScreen";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";
import { AccountMenuPopover } from "./AccountMenuPopover";
import { AndroidWorkspaceNavigation } from "./AndroidWorkspaceNavigation";
import { BotsTabScreen } from "./BotsTabScreen";
import { WorkspaceTabsContext, useWorkspaceTabs } from "./WorkspaceTabsContext";
import { WorkspaceTabPanes } from "./WorkspaceTabPanes";
import type { WorkspaceTab } from "./workspace-tabs-state";
import { useSelectWorkspaceTab } from "./useSelectWorkspaceTab";
import { useHardwareBack } from "../../lib/backHandler";
import { useAndroidControlSizing } from "../../components/ui/useAndroidControlSizing";
import { useConnectionSurfaceTab } from "./connection-surface";

const TABS: readonly WorkspaceTab[] = NAVIGATION_TAB_ORDER;

export function WorkspaceRootScreen(props: {
  readonly route?: { readonly params?: { readonly tab?: WorkspaceTab } };
}) {
  const navigation = useNavigation();
  const { layout, startNewTask } = useAdaptiveWorkspaceLayout();
  const workspace = useWorkspaceTabs()!;
  const { dispatch } = workspace;
  const rawTab = props.route?.params?.tab;
  const linkedTab =
    typeof rawTab === "string" ? (parseWorkspaceTabLinkPath(rawTab) ?? undefined) : undefined;
  useEffect(() => {
    if (!linkedTab) return;
    dispatch({ type: "select", tab: linkedTab });
    (navigation as { setParams?: (params: { tab?: WorkspaceTab }) => void }).setParams?.({
      tab: undefined,
    });
  }, [dispatch, linkedTab, navigation]);
  const enabled = useEnabledNavigationTabs();
  const insets = useSafeAreaInsets();
  const { fabClearance } = useAndroidControlSizing();
  const [accountMenuOpen, setAccountMenuOpen] = useState(false);
  const openAccountMenu = useCallback(() => setAccountMenuOpen(true), []);
  const closeAccountMenu = useCallback(() => setAccountMenuOpen(false), []);
  const floatsButtons = workspace.state.selectedTab === "threads";
  const context = useMemo(
    () => ({
      ...workspace,
      bottomClearance: floatsButtons ? fabClearance + 16 : 16,
    }),
    [workspace, fabClearance, floatsButtons],
  );
  const tab = workspace.state.selectedTab;
  useConnectionSurfaceTab(tab, workspace.settingsOpen);
  const selectTab = useSelectWorkspaceTab();
  // Tabs are panes of Home, not routes, so Back has nothing to pop and would leave the app.
  // An open search keeps Back for itself.
  useHardwareBack(
    tab !== "bots" &&
      enabled.includes("bots") &&
      workspace.state.tabs[tab].searchMode === "resting",
    () => {
      selectTab("bots");
      return true;
    },
  );

  if (layout.usesSplitView) {
    if (enabled.length === 0) return <View className="flex-1 bg-screen" />;
    return (
      <>
        <WorkspaceTabPanes
          tabs={TABS}
          selected={tab}
          renderTab={(currentTab) =>
            currentTab === "bots" ? (
              <BotsTabScreen onOpenAccountMenu={openAccountMenu} />
            ) : currentTab === "threads" ? (
              <HomeRouteScreen />
            ) : (
              <WorkspaceExtraTab tab={currentTab} onOpenAccountMenu={openAccountMenu} />
            )
          }
        />
        <AccountMenuPopover open={accountMenuOpen} onClose={closeAccountMenu} />
      </>
    );
  }

  return (
    <WorkspaceTabsContext value={context}>
      <View className="flex-1 bg-header">
        <NativeStackScreenOptions options={{ headerShown: false }} />
        <SafeAreaInsetsContext value={{ ...insets, bottom: 0 }}>
          {enabled.length === 0 ? (
            <WorkspaceNoTabs />
          ) : (
            <WorkspaceTabPanes
              tabs={TABS}
              selected={tab}
              renderTab={(currentTab) =>
                currentTab === "bots" ? (
                  <BotsTabScreen onOpenAccountMenu={openAccountMenu} />
                ) : currentTab === "threads" ? (
                  <HomeRouteScreen />
                ) : (
                  <WorkspaceExtraTab tab={currentTab} onOpenAccountMenu={openAccountMenu} />
                )
              }
            />
          )}
        </SafeAreaInsetsContext>
        <AndroidWorkspaceNavigation onNewThread={startNewTask} />
        <AccountMenuPopover open={accountMenuOpen} onClose={closeAccountMenu} />
      </View>
    </WorkspaceTabsContext>
  );
}
