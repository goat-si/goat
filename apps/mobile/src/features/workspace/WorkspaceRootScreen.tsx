import { WorkspaceTabBody } from "./WorkspaceTabBody";
import { WorkspaceNoTabs } from "./WorkspaceNoTabs";
import { useEnabledNavigationTabs } from "./navigation-tabs";
import { localizedWorkspaceTabLabel } from "./workspace-tab-labels";
import { useSafeGT } from "../../i18n/safeGT";
import { requireOptionalNativeModule } from "expo";
import * as Linking from "expo-linking";
import { useNavigation } from "@react-navigation/native";
import {
  createElement,
  use,
  useCallback,
  useEffect,
  useEffectEvent,
  useMemo,
  useRef,
  useState,
  type ComponentType,
  type ReactNode,
} from "react";
import { Platform, View, useWindowDimensions } from "react-native";
import { useKeyboardState } from "react-native-keyboard-controller";
import { SafeAreaInsetsContext, useSafeAreaInsets } from "react-native-safe-area-context";

import { CompactBrandTitle } from "../../components/CompactBrandTitle";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import { NativePrimaryColumnContext } from "../../native/v5-workspace-context";
import { isDuoDevice } from "../../lib/device-type";
import { NATIVE_LIQUID_GLASS_SUPPORTED } from "../../native/native-glass";
import { useWorkspaceSurface } from "./useWorkspaceSurface";
import {
  useDeviceType,
  useDuoBottomBarInset,
  useNativeColumnLayoutMetrics,
  useNativeLayoutMetrics,
} from "../../native/native-layout-metrics";
import { NativeColumnLayoutMetricsContext } from "../../native/native-column-layout-metrics-context";
import {
  NativeHeaderHeightProvider,
  useNativeHeaderHeightContext,
} from "../../native/headerHeightBridge";
import { NativeHeaderTopInsetConsumedContext } from "../../native/NativeHeaderTopInset";
import { HomeRouteScreen } from "../home/deferredHomeRouteScreen";
import { dispatchHardwareKeyboardCommand } from "../keyboard/hardwareKeyboardCommands";
import { WorkspaceConnectionTitle } from "../home/WorkspaceConnectionTitle";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";
import {
  isMobilePreviewDemoAllowed,
  parseDemoDeepLink,
  parseDemoSceneSpec,
  setMobilePreviewDemoState,
  useMobilePreviewDemoState,
} from "../showcase/mobilePreviewDemo";
import { AccountAvatarButton, AccountMenuPopover } from "./AccountMenuPopover";
import { BotsTabScreen } from "./BotsTabScreen";
import { ThreadsTabHeader } from "./ThreadsTabHeader";
import { NewTerminalSheet } from "../terminal/NewTerminalSheet";
import { WorkspaceSectionToolbar } from "./WorkspaceSectionToolbar";
import { WorkspaceToolbar } from "./WorkspaceToolbar";
import { useThreadsTabFilter } from "./threadsTabFilter";
import { WorkspaceTabHeaderAboveContext } from "./workspace-tab-header-context";
import { WorkspaceMuseDock, museDockBottomClearance } from "./WorkspaceMuseDock";
import {
  WorkspaceTabsContext,
  WorkspaceTabsProvider,
  useWorkspaceTabs,
} from "./WorkspaceTabsContext";
import {
  WORKSPACE_DOCK,
  resolveWorkspaceChrome,
  workspaceSearchBottomClearance,
  workspaceDockBottomClearance,
  workspaceToolbarHeight,
  type WorkspaceTab,
} from "./workspace-tabs-state";
import { parseWorkspaceTabLinkPath } from "../../lib/appLinking";
import { useAppActive } from "../../lib/appState";
import {
  useCompactWorkspaceTabs,
  useSidebarWorkspaceTabs,
  useSystemWorkspaceTabBar,
} from "./useSystemWorkspaceTabBar";
import { openSettings } from "../settings/settings-navigation";
import { useSelectWorkspaceTab } from "./useSelectWorkspaceTab";
import { useConnectionSurfaceTab } from "./connection-surface";

type TabWithAccountMenuProps = { readonly onOpenAccountMenu: () => void };
type DemoViewProps = {
  readonly onOpenAccountMenu: () => void;
  readonly onNewTask: () => void;
};
type AndroidHeaderProps = {
  readonly title: string;
  readonly titleContent?: ReactNode;
  readonly actions?: ReadonlyArray<{
    readonly accessibilityLabel: string;
    readonly icon: string;
    readonly onPress: () => void;
  }>;
};

let settingsRouteScreenComponent: ComponentType | undefined;
function DeferredSettingsRouteScreen() {
  settingsRouteScreenComponent ??= (
    require("../settings/SettingsRouteScreen") as { readonly SettingsRouteScreen: ComponentType }
  ).SettingsRouteScreen;
  return createElement(settingsRouteScreenComponent);
}

let inboxTabScreenComponent: ComponentType<TabWithAccountMenuProps> | undefined;
function DeferredInboxTabScreen(props: TabWithAccountMenuProps) {
  inboxTabScreenComponent ??= (
    require("./InboxTabScreen") as { readonly InboxTabScreen: ComponentType<TabWithAccountMenuProps> }
  ).InboxTabScreen;
  return createElement(inboxTabScreenComponent, props);
}

let libraryTabScreenComponent: ComponentType<TabWithAccountMenuProps> | undefined;
function DeferredLibraryTabScreen(props: TabWithAccountMenuProps) {
  libraryTabScreenComponent ??= (
    require("./LibraryTabScreen") as { readonly LibraryTabScreen: ComponentType<TabWithAccountMenuProps> }
  ).LibraryTabScreen;
  return createElement(libraryTabScreenComponent, props);
}

let threadsTabDemoViewComponent: ComponentType<DemoViewProps> | undefined;
function DeferredThreadsTabDemoView(props: DemoViewProps) {
  threadsTabDemoViewComponent ??= (
    require("./ThreadsTabDemoView") as { readonly ThreadsTabDemoView: ComponentType<DemoViewProps> }
  ).ThreadsTabDemoView;
  return createElement(threadsTabDemoViewComponent, props);
}

let workspaceSidebarTabsComponent: ComponentType | undefined;
function DeferredWorkspaceSidebarTabs() {
  workspaceSidebarTabsComponent ??= (
    require("./WorkspaceSidebarTabs") as { readonly WorkspaceSidebarTabs: ComponentType }
  ).WorkspaceSidebarTabs;
  return createElement(workspaceSidebarTabsComponent);
}

let androidScreenHeaderComponent: ComponentType<AndroidHeaderProps> | undefined;
function DeferredAndroidScreenHeader(props: AndroidHeaderProps) {
  androidScreenHeaderComponent ??= (
    require("../../components/ui/AndroidScreenHeader") as {
      readonly AndroidScreenHeader: ComponentType<AndroidHeaderProps>;
    }
  ).AndroidScreenHeader;
  return createElement(androidScreenHeaderComponent, props);
}

function WorkspaceRootTitle(props: {
  readonly maxWidth: number;
  readonly onOpenEnvironments: () => void;
}) {
  const gt = useSafeGT();
  const { state, settingsOpen } = useWorkspaceTabs()!;
  const enabled = useEnabledNavigationTabs();
  const tabTitle = settingsOpen
    ? gt("Settings")
    : enabled.length
      ? localizedWorkspaceTabLabel(state.selectedTab, gt)
      : gt("Navigation");
  return (
    <View style={{ width: props.maxWidth, minHeight: 32, justifyContent: "center" }}>
      <WorkspaceConnectionTitle
        brand={<CompactBrandTitle accessibilityLabel={gt("GOAT, {tab}", { tab: tabTitle })} />}
        maxWidth={props.maxWidth}
        onPress={props.onOpenEnvironments}
      />
    </View>
  );
}

function WorkspaceRootContent(props: { readonly linkedTab?: WorkspaceTab }) {
  const { layout } = useAdaptiveWorkspaceLayout();
  const deviceType = useDeviceType();
  // iPhone uses the Muse floating dock on both tabs and Settings (tabs-only on Settings so users can leave Settings).
  // iPad keeps WorkspaceSidebarTabs in WorkspaceNativeTabs, and Duo keeps its dedicated bottom bar.
  const { usesMuseDock } = resolveWorkspaceChrome({
    platform: Platform.OS,
    deviceType,
    layout,
  });
  return usesMuseDock ? (
    <WorkspaceRootBody linkedTab={props.linkedTab} usesMuseDock keyboardHeight={0} />
  ) : (
    <WorkspaceRootKeyboardAwareBody linkedTab={props.linkedTab} />
  );
}

function WorkspaceRootKeyboardAwareBody(props: { readonly linkedTab?: WorkspaceTab }) {
  const keyboardHeight = useKeyboardState((keyboard) => keyboard.height);
  return (
    <WorkspaceRootBody
      linkedTab={props.linkedTab}
      usesMuseDock={false}
      keyboardHeight={keyboardHeight}
    />
  );
}

function applyDemoShowcaseRequest(
  parsed: ReturnType<typeof parseDemoDeepLink>,
  dispatch: ReturnType<typeof useWorkspaceTabs> extends infer W
    ? W extends { readonly dispatch: infer D }
      ? D
      : never
    : never,
): void {
  if (!parsed) return;
  if (parsed.reset) {
    setMobilePreviewDemoState(null);
    return;
  }
  setMobilePreviewDemoState({
    empty: parsed.empty ?? false,
    accountMenuOpen: parsed.accountMenuOpen ?? false,
    ...(parsed.librarySegment ? { librarySegment: parsed.librarySegment } : {}),
  });
  if (parsed.tab) {
    dispatch({ type: "select", tab: parsed.tab });
  }
}

function ShowcaseScenePoller(props: {
  readonly dispatch: Parameters<typeof applyDemoShowcaseRequest>[1];
}) {
  // The scene file poll runs every 300 ms, so it stops while the app is not active. The last
  // applied scene survives the pause, so returning does not apply the same scene again.
  const appActive = useAppActive();
  const lastSceneSpec = useRef("");
  const onApply = useEffectEvent((parsed: ReturnType<typeof parseDemoDeepLink>) => {
    applyDemoShowcaseRequest(parsed, props.dispatch);
  });
  // oxlint-disable-next-line goat/react-effect-budget -- dev/showcase builds only: polls the scene file the capture runner writes
  useEffect(() => {
    if (!appActive) return;
    const nativeControls = requireOptionalNativeModule<{
      getShowcaseScene?: () => string | null;
    }>("GoatNativeControls");
    const pollScene = () => {
      const raw = nativeControls?.getShowcaseScene?.()?.trim() ?? "";
      if (!raw || raw === lastSceneSpec.current) return;
      const parsed = parseDemoSceneSpec(raw);
      if (!parsed) return;
      lastSceneSpec.current = raw;
      onApply(parsed);
    };
    pollScene();
    const timer = setInterval(pollScene, 300);
    return () => clearInterval(timer);
  }, [appActive]);
  return null;
}

function WorkspaceRootBody(props: {
  readonly linkedTab?: WorkspaceTab;
  readonly usesMuseDock: boolean;
  readonly keyboardHeight: number;
}) {
  const { usesMuseDock, keyboardHeight } = props;
  const gt = useSafeGT();
  const navigation = useNavigation();
  const selectTab = useSelectWorkspaceTab();
  const [accountMenuOpen, setAccountMenuOpen] = useState(false);
  const demo = useMobilePreviewDemoState();
  const demoEnabled = demo.enabled && isMobilePreviewDemoAllowed();
  const { width: windowWidth } = useWindowDimensions();
  const { layout, startNewTask } = useAdaptiveWorkspaceLayout();
  // Compose / "+" starts a new chat at once (owner 2026-12-12: Threads has its own Terminals filter, so no
  // Chat-or-Terminal picker). The Terminals filter and its empty state open the terminal launcher directly.
  const [terminalLauncherOpen, setTerminalLauncherOpen] = useState(false);
  const openTerminalLauncher = () => setTerminalLauncherOpen(true);
  const threadsFilter = useThreadsTabFilter();
  const primaryColumn = use(NativePrimaryColumnContext);
  const columnMetrics = useNativeColumnLayoutMetrics();
  const nativeMetrics = useNativeLayoutMetrics();
  const deviceType = useDeviceType();
  const surface = useWorkspaceSurface();
  const systemTabBar = useSystemWorkspaceTabBar();
  const compactTabs = useCompactWorkspaceTabs();
  const enabled = useEnabledNavigationTabs();
  const sidebarTabs = useSidebarWorkspaceTabs();
  // On JS-split iPad (`primaryColumn === null`), WorkspaceRootScreen renders inside the right
  // detail pane rather than the left sidebar, so keep its Recessed Precision screen surface and
  // avoid extra top safe-area padding reserved for a native primary column.
  const sidebarPicker =
    sidebarTabs === "picker" ||
    (primaryColumn !== null && deviceType === "pad" && layout.usesSplitView);
  const sidebarNavigation =
    primaryColumn !== null &&
    (layout.usesSplitView ||
      deviceType === "pad" ||
      (nativeMetrics !== null && nativeMetrics.verticalBarEdge !== "none"));
  const width = columnMetrics?.width ?? windowWidth;
  const insets = useSafeAreaInsets();
  const parentHeaderHeight = useNativeHeaderHeightContext();
  const bottomBarInset = useDuoBottomBarInset();
  const workspace = useWorkspaceTabs()!;
  const { state, dispatch } = workspace;
  const { showsRootSidebarBar } = resolveWorkspaceChrome({
    platform: Platform.OS,
    deviceType,
    layout,
    verticalBarEdge: nativeMetrics?.verticalBarEdge,
    selectedTab: state.selectedTab,
    settingsOpen: workspace.settingsOpen,
  });

  // Apply deep links targeting a top-level workspace tab (e.g. goat2-dev://inbox) and clear the
  // route param so a later deep link to the same tab after switching away still takes effect.
  useEffect(() => {
    if (!props.linkedTab) return;
    dispatch({ type: "select", tab: props.linkedTab });
    (navigation as { setParams?: (params: { tab?: WorkspaceTab }) => void }).setParams?.({
      tab: undefined,
    });
  }, [dispatch, navigation, props.linkedTab]);

  // Dev/showcase deep-link and file-trigger controller (goat2-dev://demo?... or Library/Caches/GoatShowcaseScene)
  const applyDemoRequest = useEffectEvent((parsed: ReturnType<typeof parseDemoDeepLink>) => {
    applyDemoShowcaseRequest(parsed, dispatch);
  });
  // oxlint-disable-next-line goat/react-effect-budget -- dev/showcase builds only: applies demo deep links
  useEffect(() => {
    if (!isMobilePreviewDemoAllowed()) return;
    const applyUrl = (url: string | null) => {
      if (url) applyDemoRequest(parseDemoDeepLink(url));
    };
    void Linking.getInitialURL().then(applyUrl);
    const sub = Linking.addEventListener("url", (event) => applyUrl(event.url));
    return () => sub.remove();
  }, []);
  const showcasePollingAllowed = isMobilePreviewDemoAllowed();

  const openAccountMenu = useCallback(() => setAccountMenuOpen(true), []);
  const closeAccountMenu = useCallback(() => setAccountMenuOpen(false), []);

  const renderHeaderTitle = useCallback(
    () => (
      <WorkspaceRootTitle
        maxWidth={Math.max(0, width - 160)}
        onOpenEnvironments={() => openSettings(navigation, "SettingsEnvironments")}
      />
    ),
    [width, navigation],
  );
  // A custom leading item of its own: the avatar is the control, so UIKit's shared glass capsule
  // stays off (IMG_1048: the legacy headerLeft item kept it and drew a lopsided white oval).
  const renderAccountHeaderLeftItems = useCallback(
    () => [
      {
        type: "custom" as const,
        identifier: "workspace-account",
        hidesSharedBackground: true,
        element: (
          <AccountAvatarButton
            variant="nativeHeader"
            label={demoEnabled ? demo.accountName : "G"}
            onPress={openAccountMenu}
          />
        ),
      },
    ],
    [demo.accountName, demoEnabled, openAccountMenu],
  );
  // Settings is a workspace tab too; its list takes the place of the selected tab's.
  const settingsOpen = workspace.settingsOpen;
  useConnectionSurfaceTab(state.selectedTab, settingsOpen);
  const tab = state.tabs[settingsOpen ? "settings" : state.selectedTab];
  // Every phone tab draws the same WorkspaceTabHeader, so the avatar and top row never move on a
  // tab switch. iPad and Duo keep Threads' native header with its integrated search.
  const usesCustomHeader =
    !settingsOpen &&
    !sidebarNavigation &&
    (state.selectedTab === "bots" ||
      state.selectedTab === "inbox" ||
      state.selectedTab === "library" ||
      (state.selectedTab === "threads" && (demoEnabled || usesMuseDock)));
  const bottomClearance = usesMuseDock
    ? museDockBottomClearance({
        bottomInset: insets.bottom,
        showsComposer:
          !settingsOpen && (state.selectedTab === "bots" || state.selectedTab === "threads"),
      })
    : sidebarPicker
      ? workspaceDockBottomClearance({
          bottomInset: Math.max(insets.bottom, bottomBarInset ?? 0),
          keyboardHeight,
        })
      : Platform.OS === "ios" && isDuoDevice(deviceType)
        ? workspaceSearchBottomClearance({
            bottomInset: insets.bottom,
            bottomBarInset,
            keyboardHeight,
          })
        : compactTabs || deviceType === "pad"
          ? workspaceDockBottomClearance({ bottomInset: insets.bottom, keyboardHeight })
          : Platform.OS === "ios"
            ? Math.max(insets.bottom, keyboardHeight) +
              (systemTabBar || sidebarTabs || tab.searchMode !== "resting"
                ? sidebarPicker
                  ? 80
                  : 16
                : WORKSPACE_DOCK.height + WORKSPACE_DOCK.bottomGap + 16)
            : keyboardHeight > 0 && tab.searchMode !== "resting"
              ? keyboardHeight + 64
              : Math.max(insets.bottom, 12) + workspaceToolbarHeight(tab.searchMode) + 16;
  const context = useMemo(
    () => ({
      ...workspace,
      bottomClearance,
      bottomSafeArea: insets.bottom,
      usesFloatingDock: usesMuseDock,
    }),
    [workspace, bottomClearance, insets.bottom, usesMuseDock],
  );

  const nativeTitle = settingsOpen
    ? gt("Settings")
    : enabled.length
      ? localizedWorkspaceTabLabel(state.selectedTab, gt)
      : gt("Navigation");

  return (
    <WorkspaceTabsContext value={context}>
      <View
        className={`flex-1 ${sidebarPicker ? "bg-drawer" : surface.className}`}
        style={sidebarPicker ? { paddingTop: insets.top } : undefined}
      >
        {Platform.OS === "ios" ? (
          <NativeStackScreenOptions
            optionsVersion={[
              settingsOpen,
              state.selectedTab,
              state.selectionRevision,
              width,
              sidebarNavigation,
              enabled.length,
              usesCustomHeader,
              demoEnabled,
              // The leading item's initial: header factories compare by source, so a rename needs this.
              demoEnabled ? demo.accountName : "G",
              nativeTitle,
            ]}
            options={{
              title: nativeTitle,
              headerShown: !usesCustomHeader,
              headerTransparent: NATIVE_LIQUID_GLASS_SUPPORTED,
              headerStyle: NATIVE_LIQUID_GLASS_SUPPORTED
                ? { backgroundColor: "transparent" }
                : undefined,
              contentStyle: undefined,
              ...(enabled.length === 0
                ? { headerSearchBarOptions: undefined, unstable_headerRightItems: () => [] }
                : {}),
              unstable_headerLeftItems:
                settingsOpen || usesCustomHeader ? () => [] : renderAccountHeaderLeftItems,
              headerTitle:
                !usesCustomHeader && (sidebarNavigation || !settingsOpen)
                  ? renderHeaderTitle
                  : undefined,
            }}
          />
        ) : (
          <DeferredAndroidScreenHeader
            title="GOAT"
            titleContent={renderHeaderTitle()}
            actions={[
              ...(state.selectedTab === "threads"
                ? [
                    {
                      accessibilityLabel: gt("Search threads"),
                      icon: "magnifyingglass",
                      onPress: () => {
                        dispatchHardwareKeyboardCommand("focusSearch");
                      },
                    },
                  ]
                : []),
              {
                accessibilityLabel: gt("Account menu"),
                icon: "person.crop.circle",
                onPress: openAccountMenu,
              },
            ]}
          />
        )}
        <NativeHeaderTopInsetConsumedContext value={sidebarPicker}>
          <NativeHeaderHeightProvider value={sidebarPicker ? 0 : parentHeaderHeight}>
            <NativeColumnLayoutMetricsContext
              value={
                sidebarPicker && columnMetrics
                  ? { ...columnMetrics, safeArea: { ...columnMetrics.safeArea, top: 0 } }
                  : columnMetrics
              }
            >
              <SafeAreaInsetsContext
                value={
                  sidebarPicker
                    ? { ...insets, top: 0 }
                    : compactTabs && !usesMuseDock
                      ? { ...insets, bottom: 0 }
                      : insets
                }
              >
                {settingsOpen ? (
                  <WorkspaceTabBody tab="settings" onOpenAccountMenu={openAccountMenu}>
                    <DeferredSettingsRouteScreen />
                  </WorkspaceTabBody>
                ) : enabled.length === 0 ? (
                  <WorkspaceNoTabs />
                ) : state.selectedTab === "bots" ? (
                  <WorkspaceTabBody tab="bots" onOpenAccountMenu={openAccountMenu}>
                    <BotsTabScreen onOpenAccountMenu={openAccountMenu} rosterWidth={width} />
                  </WorkspaceTabBody>
                ) : state.selectedTab === "threads" ? (
                  demoEnabled ? (
                    <DeferredThreadsTabDemoView onOpenAccountMenu={openAccountMenu} onNewTask={startNewTask} />
                  ) : usesCustomHeader ? (
                    <View className="flex-1">
                      <ThreadsTabHeader onOpenAccountMenu={openAccountMenu} />
                      {/* The header above already takes the top safe area. */}
                      <SafeAreaInsetsContext value={{ ...insets, top: 0 }}>
                        <NativeHeaderTopInsetConsumedContext value>
                          <WorkspaceTabHeaderAboveContext value>
                            <WorkspaceTabBody tab="threads" onOpenAccountMenu={openAccountMenu}>
                              <HomeRouteScreen onNewTerminal={openTerminalLauncher} />
                            </WorkspaceTabBody>
                          </WorkspaceTabHeaderAboveContext>
                        </NativeHeaderTopInsetConsumedContext>
                      </SafeAreaInsetsContext>
                    </View>
                  ) : (
                    <HomeRouteScreen />
                  )
                ) : state.selectedTab === "inbox" ? (
                  <WorkspaceTabBody tab="inbox" onOpenAccountMenu={openAccountMenu}>
                    <DeferredInboxTabScreen onOpenAccountMenu={openAccountMenu} />
                  </WorkspaceTabBody>
                ) : (
                  <WorkspaceTabBody tab="library" onOpenAccountMenu={openAccountMenu}>
                    <DeferredLibraryTabScreen onOpenAccountMenu={openAccountMenu} />
                  </WorkspaceTabBody>
                )}
              </SafeAreaInsetsContext>
            </NativeColumnLayoutMetricsContext>
          </NativeHeaderHeightProvider>
        </NativeHeaderTopInsetConsumedContext>
        {showsRootSidebarBar ? (
          <DeferredWorkspaceSidebarTabs />
        ) : null}
        {usesMuseDock ? (
          <WorkspaceMuseDock
            onNewTask={startNewTask}
            onNewTerminal={openTerminalLauncher}
            composer={threadsFilter === "terminals" ? "terminal" : "thread"}
          />
        ) : null}
        {terminalLauncherOpen ? <NewTerminalSheet onClose={() => setTerminalLauncherOpen(false)} /> : null}
        {showcasePollingAllowed ? <ShowcaseScenePoller dispatch={dispatch} /> : null}
        <AccountMenuPopover
          open={accountMenuOpen}
          suppressed={settingsOpen}
          onClose={closeAccountMenu}
        />
        {/* Native iOS toolbar/search applies to Threads & Settings when not using a custom header. */}
        {enabled.length === 0 && !settingsOpen ? null : (
            settingsOpen
              ? Platform.OS === "ios"
              : state.selectedTab === "threads" && !demoEnabled && !usesCustomHeader
          ) ? (
          <WorkspaceToolbar sidebar={sidebarNavigation} onNewTask={startNewTask} />
        ) : !usesCustomHeader ? (
          <WorkspaceSectionToolbar onNewTask={startNewTask} showCompose={false} />
        ) : null}
      </View>
    </WorkspaceTabsContext>
  );
}

export function WorkspaceRootScreen(props: {
  readonly route?: { readonly params?: { readonly tab?: WorkspaceTab } };
}) {
  const { layout } = useAdaptiveWorkspaceLayout();
  const workspace = useWorkspaceTabs();
  const rawTab = props.route?.params?.tab;
  const linkedTab =
    typeof rawTab === "string" ? (parseWorkspaceTabLinkPath(rawTab) ?? undefined) : undefined;
  return Platform.OS === "android" && layout.usesSplitView ? (
    <HomeRouteScreen />
  ) : workspace ? (
    <WorkspaceRootContent linkedTab={linkedTab} />
  ) : (
    <WorkspaceTabsProvider initialTab={linkedTab}>
      <WorkspaceRootContent linkedTab={linkedTab} />
    </WorkspaceTabsProvider>
  );
}
