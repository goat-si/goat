import { WorkspaceTabBody } from "./WorkspaceTabBody";
import { WorkspaceNoTabs } from "./WorkspaceNoTabs";
import { useEnabledNavigationTabs } from "./navigation-tabs";
import { NAVIGATION_TAB_ORDER } from "./navigation-tab-order";
import {
  DeferredNewTerminalSheet,
  DeferredWorkspaceExtraTab,
} from "./deferred-workspace-parts.android";
import { useNavigation } from "@react-navigation/native";
import {
  createElement,
  useCallback,
  useEffect,
  useMemo,
  useState,
  type ComponentType,
  type ReactNode,
} from "react";
import { View } from "react-native";
import { useKeyboardState } from "react-native-keyboard-controller";
import { parseWorkspaceTabLinkPath } from "../../lib/appLinking";
import { SafeAreaInsetsContext, useSafeAreaInsets } from "react-native-safe-area-context";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import { HomeRouteScreen } from "../home/HomeRouteScreen";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";
import { AccountMenuPopover } from "./AccountMenuPopover";
import { androidFallbackBackTab } from "./android-workspace-tabs";
import { ThreadsTabHeader } from "./ThreadsTabHeader";
import { useThreadsTabFilter } from "./threadsTabFilter";
import { scheduleWorkspaceTabPreload } from "./workspace-tab-preload";
import { WorkspaceMuseDock, museDockBottomClearance } from "./WorkspaceMuseDock";
import { WorkspaceFloatingDockClearanceContext } from "./workspace-bottom-clearance-context";
import { WorkspaceTabHeaderAboveContext } from "./workspace-tab-header-context";
import { WorkspaceTabsContext, useWorkspaceTabs } from "./WorkspaceTabsContext";
import { WorkspaceTabPanes } from "./WorkspaceTabPanes";
import type { WorkspaceTab } from "./workspace-tabs-state";
import { useSelectWorkspaceTab } from "./useSelectWorkspaceTab";
import { useHardwareBack } from "../../lib/backHandler";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { useConnectionSurfaceTab } from "./connection-surface";

const TABS: readonly WorkspaceTab[] = NAVIGATION_TAB_ORDER;
// The tabs people open most, mounted hidden once the app is idle so their first visit is ready.
const PREWARM_TABS: ReadonlySet<WorkspaceTab> = new Set(["threads", "bots"]);

type BotsTabProps = { readonly onOpenAccountMenu: () => void };
let botsTabScreenComponent: ComponentType<BotsTabProps> | undefined;
function loadBotsTabScreen(): ComponentType<BotsTabProps> {
  botsTabScreenComponent ??= (
    require("./BotsTabScreen") as { readonly BotsTabScreen: ComponentType<BotsTabProps> }
  ).BotsTabScreen;
  return botsTabScreenComponent;
}
function DeferredBotsTabScreen(props: BotsTabProps) {
  return createElement(loadBotsTabScreen(), props);
}

export function WorkspaceRootScreen(props: {
  readonly route?: { readonly params?: { readonly tab?: WorkspaceTab } };
}) {
  const navigation = useNavigation();
  const { layout, startNewTask } = useAdaptiveWorkspaceLayout();
  // The composer row starts a new chat at once (owner 2026-12-12); the Terminals filter opens the terminal launcher.
  const [terminalLauncherOpen, setTerminalLauncherOpen] = useState(false);
  const openTerminalLauncher = () => setTerminalLauncherOpen(true);
  const threadsFilter = useThreadsTabFilter();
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
  const prewarmTabs = enabled.filter((candidate) => PREWARM_TABS.has(candidate));
  const { themeAppearance, themeId, systemColorsActive } = useAppearancePreferences();
  const themeResetKey = `${themeAppearance}:${themeId}:${systemColorsActive ? "1" : "0"}`;
  const insets = useSafeAreaInsets();
  const [accountMenuOpen, setAccountMenuOpen] = useState(false);
  const openAccountMenu = useCallback(() => setAccountMenuOpen(true), []);
  const closeAccountMenu = useCallback(() => setAccountMenuOpen(false), []);
  const tab = workspace.state.selectedTab;
  const showsComposer = !workspace.settingsOpen && (tab === "bots" || tab === "threads");
  useConnectionSurfaceTab(tab, workspace.settingsOpen);
  const shouldPreloadBots = !workspace.settingsOpen && tab !== "bots" && enabled.includes("bots");
  // oxlint-disable-next-line goat/react-effect-budget -- warms BotsTabScreen during idle time after Android launches on Threads
  useEffect(() => {
    if (!shouldPreloadBots) return;
    return scheduleWorkspaceTabPreload("bots", loadBotsTabScreen);
  }, [shouldPreloadBots]);
  const selectTab = useSelectWorkspaceTab();
  const fallbackBackTab = androidFallbackBackTab(enabled, tab);
  // Tabs are panes of Home, not routes, so Back has nothing to pop and would leave the app.
  // An open search keeps Back for itself.
  useHardwareBack(
    fallbackBackTab !== null && workspace.state.tabs[tab].searchMode === "resting",
    () => {
      if (!fallbackBackTab) return false;
      selectTab(fallbackBackTab);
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
          resetKey={themeResetKey}
          prewarm={prewarmTabs}
          renderTab={(currentTab) =>
            currentTab === "bots" ? (
              <DeferredBotsTabScreen onOpenAccountMenu={openAccountMenu} />
            ) : currentTab === "threads" ? (
              <HomeRouteScreen />
            ) : (
              <DeferredWorkspaceExtraTab tab={currentTab} onOpenAccountMenu={openAccountMenu} />
            )
          }
        />
        <AccountMenuPopover open={accountMenuOpen} onClose={closeAccountMenu} />
      </>
    );
  }

  return (
    <WorkspaceKeyboardClearance
      workspace={workspace}
      bottomInset={insets.bottom}
      showsComposer={showsComposer}
    >
      <View className="flex-1 bg-screen">
        <NativeStackScreenOptions options={{ headerShown: false }} />
        {enabled.length === 0 ? (
          <WorkspaceNoTabs />
        ) : (
          <WorkspaceTabPanes
            tabs={TABS}
            selected={tab}
            resetKey={themeResetKey}
            prewarm={prewarmTabs}
            renderTab={(currentTab) =>
              currentTab === "bots" ? (
                <WorkspaceTabBody tab="bots" onOpenAccountMenu={openAccountMenu}>
                  <DeferredBotsTabScreen onOpenAccountMenu={openAccountMenu} />
                </WorkspaceTabBody>
              ) : currentTab === "threads" ? (
                <View className="flex-1">
                  <ThreadsTabHeader onOpenAccountMenu={openAccountMenu} />
                  {/* The header above already takes the top safe area. */}
                  <SafeAreaInsetsContext value={{ ...insets, top: 0 }}>
                    <WorkspaceTabHeaderAboveContext value>
                      <WorkspaceTabBody tab="threads" onOpenAccountMenu={openAccountMenu}>
                        <HomeRouteScreen onNewTerminal={openTerminalLauncher} />
                      </WorkspaceTabBody>
                    </WorkspaceTabHeaderAboveContext>
                  </SafeAreaInsetsContext>
                </View>
              ) : (
                <WorkspaceTabBody tab={currentTab} onOpenAccountMenu={openAccountMenu}>
                  <DeferredWorkspaceExtraTab tab={currentTab} onOpenAccountMenu={openAccountMenu} />
                </WorkspaceTabBody>
              )
            }
          />
        )}
        <WorkspaceMuseDock
          onNewTask={startNewTask}
          onNewTerminal={openTerminalLauncher}
          composer={threadsFilter === "terminals" ? "terminal" : "thread"}
        />
        {terminalLauncherOpen ? <DeferredNewTerminalSheet onClose={() => setTerminalLauncherOpen(false)} /> : null}
        <AccountMenuPopover open={accountMenuOpen} onClose={closeAccountMenu} />
      </View>
    </WorkspaceKeyboardClearance>
  );
}

/**
 * The only part of the workspace root that follows the keyboard: a show or hide re-renders this provider and the
 * clearance consumers (the dock, tab content padding), never the root and its tab panes.
 */
function WorkspaceKeyboardClearance(props: {
  readonly workspace: NonNullable<ReturnType<typeof useWorkspaceTabs>>;
  readonly bottomInset: number;
  readonly showsComposer: boolean;
  readonly children: ReactNode;
}) {
  const { workspace, bottomInset, showsComposer } = props;
  const keyboardVisible = useKeyboardState((keyboard) => keyboard.isVisible);
  const bottomClearance = keyboardVisible
    ? 16
    : museDockBottomClearance({ bottomInset, showsComposer });
  const context = useMemo(
    () => ({
      ...workspace,
      bottomClearance,
      bottomSafeArea: bottomInset,
    }),
    [workspace, bottomClearance, bottomInset],
  );
  return (
    <WorkspaceTabsContext value={context}>
      <WorkspaceFloatingDockClearanceContext value={bottomClearance}>
        {props.children}
      </WorkspaceFloatingDockClearanceContext>
    </WorkspaceTabsContext>
  );
}
