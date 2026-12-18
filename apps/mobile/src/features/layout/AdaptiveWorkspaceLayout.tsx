import { SafeAreaInsetsContext, useSafeAreaInsets } from "react-native-safe-area-context";
import { WorkspaceColumnsRendererContext, WorkspacePresentationHostContext } from "./workspace-presentation-context";
import { AdaptiveWorkspaceContext, useAdaptiveWorkspaceLayout } from "./adaptive-workspace-context";
import { threadSelectionDeferral } from "./deferred-navigation";
import { uuidv4 } from "../../lib/uuid";
import type { EnvironmentProject, EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { EnvironmentId, ThreadId, type SidebarProjectGroupingMode } from "@goat2/contracts";
import { useAtomValue } from "@effect/atom-react";
import { CommonActions, useFocusEffect, useNavigation } from "@react-navigation/native";
import { use, useCallback, useDeferredValue, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Keyboard, Platform, useWindowDimensions, View } from "react-native";
import { KeyboardController } from "react-native-keyboard-controller";
import Animated from "react-native-reanimated";
import { AsyncResult } from "effect/reactivity";

import {
  ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH,
  ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH,
  ANDROID_LARGE_TABLET_MIN_WIDTH,
  SPLIT_SIDEBAR_MIN_WIDTH,
  constrainAuxiliaryPaneWidth,
  deriveFileInspectorPaneLayout,
  alignListPaneToHinge,
  deriveLayout,
  type VerticalHinge,
  deriveWorkspacePaneLayout,
  nativeInspectorColumnWidth,
  isPrimarySidebarPinned,
  isWorkspaceListPath,
  type WorkspaceAuxiliaryPaneRole,
} from "../../lib/layout";
import { scopedThreadKey } from "../../lib/scopedEntities";
import type { ThreadListFilters } from "../../persistence/mobile-preferences";
import { appAtomRegistry } from "../../state/atom-registry";
import { environmentProjects } from "../../state/projects";
import { environmentThreadShells } from "../../state/threads";
import { withKnownPullRequestSummary } from "../../state/use-thread-pr";
import { mobilePreferencesAtom } from "../../state/preferences";
import { savedConnectionsByIdAtom } from "../../state/use-remote-environment-registry";
import { DEFAULT_MOBILE_PROJECT_GROUPING_SETTINGS, resolveMobileProjectGroupingSettings } from "../../state/project-grouping";
import { parseActiveThreadPath, useHardwareKeyboardCommand } from "../keyboard/hardwareKeyboardCommands";
import { deferredScreen } from "./deferredRouteScreen";
import { SplitSidebarHome } from "./SplitSidebarHome";
import { AndroidWorkspaceNavigation, ANDROID_WORKSPACE_RAIL_WIDTH } from "../workspace/AndroidWorkspaceNavigation";
import { WorkspaceMuseDock } from "../workspace/WorkspaceMuseDock";
import { AndroidWorkspaceSidebar } from "../workspace/AndroidWorkspaceSidebar";
import {
  noteCommittedDetailPrep,
  selectWorkspaceDetail,
  workspaceDetailPrepKey,
  type WorkspaceDetail,
  type WorkspaceDetailSheet,
} from "../workspace/workspace-detail-selection";
import {
  captureWorkspaceDetailTapSnapshot,
  isWorkspaceDetailTapStillValid,
  startOpeningDetail,
} from "../workspace/useSelectWorkspaceDetail";
import { useWorkspaceTabs } from "../workspace/WorkspaceTabsContext";
import { HomeListOptionsProvider } from "../home/home-list-options";
import { workspaceConnections } from "../../state/workspace";
import { buildHomeProjectScopes, resolveHomeProjectFilterScope } from "../home/homeThreadList";
import { newTaskDestination, newTaskFilteredProject, newTaskNoProjectDefault, noProjectStartLocation, rememberNewTaskStartLocation, NO_PROJECT_START_LOCATION_ID } from "../threads/new-task-project-selection";
import { usePendingTaskListActions } from "../home/usePendingTaskListActions";
import { useOpenThreadPullRequests } from "../threads/use-open-thread-pull-requests";
import { RenderErrorBoundary, RenderFailureView } from "../../components/RenderErrorBoundary";
import { WorkspaceInspectorPane } from "./workspace-inspector-pane";
import { WorkspaceContentWidthContext, WorkspaceSettledContentWidthContext } from "./workspace-content-width";
import { NativeWorkspaceModeContext, NativeWorkspaceInspectorContext } from "../../native/v5-workspace-context";
import { useNativeLayoutMetrics } from "../../native/native-layout-metrics";
import {
  deriveDetailFrame,
  deriveFoldWorkspaceBand,
  deriveHingeSafeContentPlacement,
  verticalHingeOf,
} from "../../lib/adaptive-viewport";
import { useAdaptiveViewport, useRegisterDetailFrame, WorkspaceFoldBandContext } from "../../native/adaptive-layout-context";
import { useAndroidWorkspaceRoot } from "../workspace/AndroidWorkspaceTabsProvider";
import { openSettings } from "../settings/settings-navigation";
import { rootStackState } from "../../lib/root-stack-reset";
import { currentWorkspaceSelections, workspaceSelectionCheck } from "../workspace/workspace-selection-store";
import { openWorkspaceTabOnRootStack, unlessTabSelectedSince } from "../workspace/workspace-tab-switch";
import { resolveWorkspaceChrome, workspaceTabOf, type WorkspaceTab } from "../workspace/workspace-tabs-state";
import { workspaceRoutesOf } from "./workspace-overlay-routes";
import { useAndroidContentStyles } from "./android-content-styles";
import { useAuxiliaryPaneFocus } from "./auxiliary-pane-focus";
import { AndroidSplitKeyboardObserver, useWorkspacePaneAnimations } from "./android-split-helpers";

export { useAdaptiveWorkspaceLayout };
export { useRegisterWorkspaceInspector } from "./useRegisterWorkspaceInspector";

export function useAdaptiveWorkspacePaneRole(role: WorkspaceAuxiliaryPaneRole) {
  const { activateAuxiliaryPaneRole } = useAdaptiveWorkspaceLayout();
  useFocusEffect(() => activateAuxiliaryPaneRole(role));
}

interface AdaptiveWorkspaceLayoutProps {
  readonly children: ReactNode;
  readonly pathname: string;
  readonly workspaceRouteKey: string | undefined;
  readonly selectedPullRequestKey?: string | null;
}

interface ContentProps extends AdaptiveWorkspaceLayoutProps {
  readonly projectGroupingMode: SidebarProjectGroupingMode;
  readonly savedThreadListFilters?: ThreadListFilters | undefined;
}

// The split sidebar creates both elements, but its tab host decides when each actually mounts.
// Resolve synchronously there, including hidden mounts, without loading either list on phones.
type SidebarBotListProps = { readonly showSegments: boolean; readonly visible: boolean };
const MobileBotList = deferredScreen(
  () => (require("../goat-bot/MobileBotList") as { MobileBotList: React.ComponentType<SidebarBotListProps> }).MobileBotList,
);

/** Isolates sidebar-only PR/pending-task hooks so iOS and compact phones never subscribe. */
function AndroidSidebarBridge(props: {
  readonly enabled: boolean;
  readonly primarySidebarVisible: boolean;
  readonly onStartNewTask: () => void;
  readonly width: number;
  readonly onRequestVisibility: () => void;
  readonly selectedThreadKey: string | null;
  readonly onOpenDecisions: () => void;
  readonly onOpenSettings: () => void;
  readonly onOpenEnvironmentSettings: () => void;
  readonly onNewThreadInProject: (project: EnvironmentProject) => void;
  readonly onNewThreadOnBranch: (thread: EnvironmentThreadShell) => void;
  readonly onSelectThreadRoute: (params: ReactNavigation.RootParamList["Thread"]) => void;
  readonly onSelectThread: (thread: EnvironmentThreadShell) => void;
  readonly onSearchQueryChange: (query: string) => void;
  readonly searchQuery: string;
}) {
  const { onSelectThreadRoute, ...rest } = props;
  const handleOpenThreadPullRequests = useOpenThreadPullRequests();
  const { openPendingTask: handleOpenPendingTask } = usePendingTaskListActions(onSelectThreadRoute);
  return (
    <SplitSidebarHome
      {...rest}
      onOpenPendingTask={handleOpenPendingTask}
      onOpenThreadPullRequests={handleOpenThreadPullRequests}
    />
  );
}

export function AdaptiveWorkspaceLayout(props: AdaptiveWorkspaceLayoutProps) {
  const preferencesResult = useAtomValue(mobilePreferencesAtom);
  const nativeWorkspace = use(NativeWorkspaceModeContext);
  if (!AsyncResult.isSuccess(preferencesResult)) {
    if (!AsyncResult.isFailure(preferencesResult)) return null;
    const contentProps: ContentProps = {
      ...props,
      projectGroupingMode: DEFAULT_MOBILE_PROJECT_GROUPING_SETTINGS.sidebarProjectGroupingMode,
    };
    return nativeWorkspace ? (
      <NativeAdaptiveWorkspaceLayout {...contentProps} />
    ) : (
      <ColumnsAdaptiveWorkspaceLayout {...contentProps} />
    );
  }
  const groupingSettings = resolveMobileProjectGroupingSettings(preferencesResult.value);
  const contentProps: ContentProps = {
    ...props,
    projectGroupingMode: groupingSettings.sidebarProjectGroupingMode,
    savedThreadListFilters: preferencesResult.value.threadListFilters,
  };
  return nativeWorkspace ? (
    <NativeAdaptiveWorkspaceLayout {...contentProps} />
  ) : (
    <ColumnsAdaptiveWorkspaceLayout {...contentProps} />
  );
}

function useAdaptiveWorkspaceCore(props: ContentProps, nativeWorkspace: boolean, hinge: VerticalHinge | null) {
  const projectGroupingMode = props.projectGroupingMode;
  const windowDimensions = useWindowDimensions();
  const nativeMetrics = useNativeLayoutMetrics();
  const { width: viewportWidth, height } = nativeMetrics ?? windowDimensions;
  const pathname = props.pathname;
  const workspace = useWorkspaceTabs();
  const androidSettingsOpen = useAndroidWorkspaceRoot()?.settingsOpen ?? false;
  const safeAreaInsets = useSafeAreaInsets();
  const workspacePage =
    Platform.OS === "android" &&
    (androidSettingsOpen || workspace?.state.selectedTab === "inbox" || workspace?.state.selectedTab === "library");
  const navigation = useNavigation();
  const activeRoleOwner = useRef<symbol | null>(null);
  const [primarySidebarPreferredVisible, setPrimarySidebarPreferredVisible] = useState(true);
  const [supplementaryPanePreferredVisible, setSupplementaryPanePreferredVisible] = useState(true);
  const [supplementaryPanePreferredWidth, setSupplementaryPanePreferredWidth] = useState<number | null>(null);
  const [fileInspectorPreferredVisible, setFileInspectorPreferredVisible] = useState(true);
  const [nativeInspectorFraction, setNativeInspectorFraction] = useState(0.4);
  const [fileInspectorPreferredWidth, setFileInspectorPreferredWidth] = useState<number | null>(null);
  const [primarySidebarSearchQuery, setPrimarySidebarSearchQuery] = useState("");
  const horizontalSafeArea = nativeMetrics
    ? (nativeMetrics.safeArea.left ?? 0) + (nativeMetrics.safeArea.right ?? 0)
    : Platform.OS === "android"
      ? safeAreaInsets.left + safeAreaInsets.right
      : 0;
  const usableViewportWidth = Math.max(0, viewportWidth - horizontalSafeArea);
  const compactAndroidRail = Platform.OS === "android" && usableViewportWidth < ANDROID_LARGE_TABLET_MIN_WIDTH;
  const androidRailWidth = compactAndroidRail ? ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH : ANDROID_WORKSPACE_RAIL_WIDTH;
  const baseLayout = useMemo(
    () =>
      deriveLayout({
        width: viewportWidth,
        height,
        platform: Platform.OS,
        leadingWidth: Platform.OS === "android" ? androidRailWidth : 0,
        horizontalSafeArea,
        nativeMetrics,
        nativeWorkspace,
      }),
    [androidRailWidth, height, horizontalSafeArea, viewportWidth, nativeMetrics, nativeWorkspace],
  );
  const { focusedAuxiliaryPaneRole, focusAuxiliaryPane } = useAuxiliaryPaneFocus(baseLayout.usesSplitView);
  const [overlaySidebar, setOverlaySidebar] = useState({
    active: baseLayout.primarySidebarOverlaysContent,
    pathname,
    visible: isWorkspaceListPath(pathname),
    keepOpenFor: null as string | null,
  });
  if (
    overlaySidebar.active !== baseLayout.primarySidebarOverlaysContent ||
    (overlaySidebar.active && overlaySidebar.pathname !== pathname)
  ) {
    setOverlaySidebar({
      active: baseLayout.primarySidebarOverlaysContent,
      pathname,
      visible:
        isWorkspaceListPath(pathname) ||
        (overlaySidebar.keepOpenFor !== null && overlaySidebar.keepOpenFor === props.workspaceRouteKey),
      keepOpenFor: null,
    });
  }
  const preferredSidebarVisible = baseLayout.primarySidebarOverlaysContent
    ? overlaySidebar.visible
    : primarySidebarPreferredVisible;
  const primarySidebarPinned = isPrimarySidebarPinned({
    pathname,
    nativeWorkspace,
    usesSplitView: baseLayout.usesSplitView,
  });
  const [composerEditing, setComposerEditing] = useState(false);
  const shouldObserveSplitKeyboard =
    Platform.OS === "android" && baseLayout.usesSplitView && compactAndroidRail && composerEditing;
  const [softKeyboardVisible, setSoftKeyboardVisible] = useState(false);
  if (!shouldObserveSplitKeyboard && softKeyboardVisible) {
    setSoftKeyboardVisible(false);
  }
  const composerKeyboardActive = useDeferredValue(shouldObserveSplitKeyboard && softKeyboardVisible);
  const showPrimarySidebar =
    !workspacePage && (primarySidebarPinned || (preferredSidebarVisible && !composerKeyboardActive));
  const shouldRenderNavigationRail = resolveWorkspaceChrome({ platform: Platform.OS, deviceType: "phone", layout: baseLayout }).androidRail;
  const navigationRailWidth = shouldRenderNavigationRail && (showPrimarySidebar || workspacePage) ? androidRailWidth : 0;
  const layout = useMemo(
    () =>
      alignListPaneToHinge({
        layout: baseLayout,
        hinge,
        viewportWidth,
        leadingWidth: navigationRailWidth,
        leftInset: Platform.OS === "android" ? safeAreaInsets.left : 0,
        rightInset: Platform.OS === "android" ? safeAreaInsets.right : 0,
        minSidebarWidth: compactAndroidRail ? ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH : SPLIT_SIDEBAR_MIN_WIDTH,
      }),
    [baseLayout, compactAndroidRail, hinge, navigationRailWidth, safeAreaInsets.left, safeAreaInsets.right, viewportWidth],
  );
  const width = viewportWidth - navigationRailWidth;
  const nativeInspectorWidth = nativeInspectorColumnWidth({
    viewportWidth,
    horizontalSafeArea,
    fraction: nativeInspectorFraction,
  });
  const fileInspector = useMemo(
    () =>
      deriveFileInspectorPaneLayout({
        layout,
        viewportWidth: width,
        preferredWidth: fileInspectorPreferredWidth ?? undefined,
      }),
    [fileInspectorPreferredWidth, layout, width],
  );
  const auxiliaryPaneRole: WorkspaceAuxiliaryPaneRole =
    focusedAuxiliaryPaneRole ?? (/\/files(?:\/|$)/.test(pathname) ? "inspector" : "supplementary");
  const auxiliaryPanePreferredVisible =
    !workspacePage &&
    (auxiliaryPaneRole === "inspector" ? fileInspectorPreferredVisible : supplementaryPanePreferredVisible);
  const auxiliaryPanePreferredWidth =
    auxiliaryPaneRole === "inspector" ? fileInspectorPreferredWidth : supplementaryPanePreferredWidth;
  const panes = useMemo(
    () =>
      deriveWorkspacePaneLayout({
        layout,
        viewportWidth: width,
        nativeWorkspace,
        nativeInspectorWidth,
        horizontalSafeArea,
        primarySidebarPreferredVisible: showPrimarySidebar,
        auxiliaryPanePreferredVisible,
        auxiliaryPaneRole,
        auxiliaryPanePreferredWidth: auxiliaryPanePreferredWidth ?? undefined,
      }),
    [
      auxiliaryPanePreferredVisible,
      auxiliaryPaneRole,
      auxiliaryPanePreferredWidth,
      layout,
      nativeWorkspace,
      nativeInspectorWidth,
      horizontalSafeArea,
      showPrimarySidebar,
      width,
    ],
  );
  const [workspaceInspector, setWorkspaceInspector] = useState<{
    readonly render: () => ReactNode;
    readonly active: boolean;
  } | null>(null);
  const workspaceInspectorOwner = useRef<symbol | null>(null);
  const registerWorkspaceInspector = useCallback((render: () => ReactNode) => {
    const owner = Symbol("workspace-inspector");
    workspaceInspectorOwner.current = owner;
    setWorkspaceInspector({ render, active: true });
    return () => {
      if (workspaceInspectorOwner.current !== owner) return;
      setWorkspaceInspector((current) => (current === null ? null : { ...current, active: false }));
    };
  }, []);
  const handleWorkspaceInspectorClosed = useCallback(() => {
    setWorkspaceInspector((current) => (current !== null && !current.active ? null : current));
  }, []);

  const latestRef = useRef({
    layout,
    panes,
    fileInspector,
    pathname,
    navigation,
    workspace,
    projectGroupingMode,
    primarySidebarPinned,
    primarySidebarPreferredVisible,
    preferredSidebarVisible,
    composerKeyboardActive,
    auxiliaryPaneRole,
    width,
    focusAuxiliaryPane,
  });
  useLayoutEffect(() => {
    latestRef.current = {
      layout,
      panes,
      fileInspector,
      pathname,
      navigation,
      workspace,
      projectGroupingMode,
      primarySidebarPinned,
      primarySidebarPreferredVisible,
      preferredSidebarVisible,
      composerKeyboardActive,
      auxiliaryPaneRole,
      width,
      focusAuxiliaryPane,
    };
  }, [
    layout,
    panes,
    fileInspector,
    pathname,
    navigation,
    workspace,
    projectGroupingMode,
    primarySidebarPinned,
    primarySidebarPreferredVisible,
    preferredSidebarVisible,
    composerKeyboardActive,
    auxiliaryPaneRole,
    width,
    focusAuxiliaryPane,
  ]);

  const activateAuxiliaryPaneRole = useCallback((role: WorkspaceAuxiliaryPaneRole) => {
    const owner = Symbol(role);
    activeRoleOwner.current = owner;
    latestRef.current.focusAuxiliaryPane(role, true);
    return () => {
      if (activeRoleOwner.current !== owner) return;
      activeRoleOwner.current = null;
      latestRef.current.focusAuxiliaryPane(null, false);
    };
  }, []);
  const setPrimarySidebarVisible = useCallback((visible: boolean) => {
    if (latestRef.current.layout.primarySidebarOverlaysContent) {
      setOverlaySidebar((current) => ({ ...current, visible }));
    } else {
      setPrimarySidebarPreferredVisible(visible);
    }
  }, []);
  const togglePrimarySidebar = useCallback(() => {
    const current = latestRef.current;
    if (current.primarySidebarPinned) return;
    if (current.composerKeyboardActive) {
      void KeyboardController.dismiss();
      if (current.primarySidebarPreferredVisible) return;
    }
    if (!current.panes.primarySidebarVisible && current.panes.primarySidebarSuppressedByAuxiliary) {
      setFileInspectorPreferredVisible(false);
      setPrimarySidebarPreferredVisible(true);
      return;
    }
    setPrimarySidebarVisible(!current.preferredSidebarVisible);
  }, [setPrimarySidebarVisible]);
  const revealPrimarySidebar = useCallback(() => {
    const current = latestRef.current;
    if (current.composerKeyboardActive) void KeyboardController.dismiss();
    if (current.panes.primarySidebarSuppressedByAuxiliary) setFileInspectorPreferredVisible(false);
    setPrimarySidebarVisible(true);
  }, [setPrimarySidebarVisible]);
  const handleToggleSidebarCommand = useCallback(() => {
    togglePrimarySidebar();
    return true;
  }, [togglePrimarySidebar]);
  useHardwareKeyboardCommand(primarySidebarPinned ? [] : (["toggleSidebar"] as const), handleToggleSidebarCommand);
  const showAuxiliaryPane = useCallback((role: WorkspaceAuxiliaryPaneRole) => {
    if (role === "inspector") {
      latestRef.current.focusAuxiliaryPane("inspector", false);
      setFileInspectorPreferredVisible(true);
      return;
    }
    latestRef.current.focusAuxiliaryPane("supplementary", false);
    setSupplementaryPanePreferredVisible(true);
  }, []);
  const handleOpenFilesCommand = useCallback(() => {
    const current = latestRef.current;
    const activeThread = parseActiveThreadPath(current.pathname);
    if (!current.layout.usesSplitView || !current.fileInspector.supported || activeThread === null) return false;
    showAuxiliaryPane("inspector");
    if (/\/files(?:\/|$)/.test(current.pathname)) return true;
    current.navigation.navigate("ThreadFiles", activeThread);
    return true;
  }, [showAuxiliaryPane]);
  useHardwareKeyboardCommand("files", handleOpenFilesCommand);
  const toggleAuxiliaryPane = useCallback(() => {
    if (latestRef.current.auxiliaryPaneRole === "inspector") {
      setFileInspectorPreferredVisible((current) => !current);
      return;
    }
    setSupplementaryPanePreferredVisible((current) => !current);
  }, []);
  const setAuxiliaryPaneWidth = useCallback((nextWidth: number) => {
    const current = latestRef.current;
    if (current.auxiliaryPaneRole === "inspector") {
      setFileInspectorPreferredWidth(constrainAuxiliaryPaneWidth({ preferredWidth: nextWidth, viewportWidth: current.width }));
      return;
    }
    setSupplementaryPanePreferredWidth(
      constrainAuxiliaryPaneWidth({ preferredWidth: nextWidth, viewportWidth: current.panes.contentPaneWidth }),
    );
  }, []);
  const openWorkspaceTab = useCallback(
    (tab: WorkspaceTab | "settings", options?: { readonly columns?: boolean }) => {
      const current = latestRef.current;
      const opened = openWorkspaceTabOnRootStack(current.navigation, tab, currentWorkspaceSelections(), {
        columns: Platform.OS === "ios" && nativeWorkspace && (options?.columns ?? current.layout.usesSplitView),
        check: workspaceSelectionCheck,
        seedPullRequest: withKnownPullRequestSummary,
      });
      if (!opened) return;
      if (current.layout.primarySidebarOverlaysContent) {
        setOverlaySidebar((prev) => ({ ...prev, visible: true, keepOpenFor: opened.opened }));
      }
    },
    [nativeWorkspace],
  );
  const handleOpenSettings = useCallback(() => openWorkspaceTab("settings"), [openWorkspaceTab]);
  const handleSelectDetail = useCallback(
    (detail: WorkspaceDetail, sheet?: WorkspaceDetailSheet) => {
      const snapshot = captureWorkspaceDetailTapSnapshot(detail);
      threadSelectionDeferral.run(
        unlessTabSelectedSince(() => {
          if (!isWorkspaceDetailTapStillValid(detail, snapshot)) return;
          const current = latestRef.current;
          if (Platform.OS === "android") Keyboard.dismiss();
          setFileInspectorPreferredVisible(false);
          if (current.layout.primarySidebarOverlaysContent) setPrimarySidebarVisible(false);
          const targetTab = workspaceTabOf(detail.name);
          if (current.workspace && current.workspace.state.selectedTab !== targetTab) {
            current.workspace.dispatch({ type: "select", tab: targetTab });
          }
          noteCommittedDetailPrep(workspaceDetailPrepKey(detail));
          startOpeningDetail(detail);
          current.navigation.dispatch(selectWorkspaceDetail(detail, sheet));
        }),
      );
    },
    [setPrimarySidebarVisible],
  );
  const handleSelectThreadRoute = useCallback(
    (params: ReactNavigation.RootParamList["Thread"]) => handleSelectDetail({ name: "Thread", params }),
    [handleSelectDetail],
  );
  const handleStartNewTask = useCallback(() => {
    const current = latestRef.current;
    const projects = appAtomRegistry.get(environmentProjects.projectsAtom);
    const state = rootStackState(current.navigation);
    const currentRoute = workspaceRoutesOf(state?.routes.slice(0, state.index + 1) ?? []).workspace.at(-1);
    const params = currentRoute?.name === "Thread" ? (currentRoute.params as ReactNavigation.RootParamList["Thread"]) : undefined;
    const first = (value: string | string[] | undefined) => (Array.isArray(value) ? value[0] : value);
    const environmentId = first(params?.environmentId);
    const threadId = first(params?.threadId);
    const projectId =
      environmentId && threadId
        ? appAtomRegistry.get(environmentThreadShells.environmentThreadIndexAtom(EnvironmentId.make(environmentId))).get(ThreadId.make(threadId))?.projectId
        : undefined;
    const preferences = appAtomRegistry.get(mobilePreferencesAtom);
    const saved = AsyncResult.isSuccess(preferences) ? preferences.value : undefined;
    const listFilters = saved?.threadListFilters;
    const listEnvironmentId =
      listFilters?.environmentId != null && appAtomRegistry.get(savedConnectionsByIdAtom)[listFilters.environmentId] !== undefined
        ? listFilters.environmentId
        : null;
    const filteredScope = resolveHomeProjectFilterScope(
      buildHomeProjectScopes({ projects, environmentId: listEnvironmentId, projectGroupingMode: current.projectGroupingMode }),
      projects,
      { selectedProjectKey: listFilters?.projectKey ?? null, projectGroupingMode: current.projectGroupingMode },
    );
    const connectedEnvironmentIds = new Set(
      appAtomRegistry
        .get(workspaceConnections.environmentsAtom)
        .filter((environment) => environment.connectionState === "connected")
        .map((environment) => environment.environmentId),
    );
    const destination = newTaskDestination({
      projects,
      projectScopes: buildHomeProjectScopes({ projects, environmentId: null, projectGroupingMode: current.projectGroupingMode }),
      connectedEnvironmentIds,
      requestId: uuidv4(),
      useLastProject: saved?.useLastProjectForNewThreads,
      currentProject: environmentId && projectId ? { environmentId, projectId } : undefined,
      filteredProject: filteredScope
        ? newTaskFilteredProject(filteredScope, listEnvironmentId, connectedEnvironmentIds, saved?.lastThreadProject)
        : undefined,
      lastProject: saved?.lastThreadProject,
    });
    if (destination.draft.projectId === undefined) {
      const environment = newTaskNoProjectDefault({ projects, connectedEnvironments: appAtomRegistry.get(workspaceConnections.environmentsAtom), preferredEnvironmentId: listEnvironmentId });
      if (environment !== null) {
        rememberNewTaskStartLocation(noProjectStartLocation(environment));
        handleSelectThreadRoute({
          draft: {
            defaultMachine: true,
            requestId: destination.draft.requestId,
            environmentId: environment,
            projectId: NO_PROJECT_START_LOCATION_ID,
          },
        });
        return;
      }
      current.navigation.dispatch(
        CommonActions.navigate("NewTaskProject", { defaultMachine: "1" }),
      );
      return;
    }
    handleSelectThreadRoute({ draft: { ...destination.draft, defaultMachine: true } });
  }, [handleSelectThreadRoute]);
  const handleNewTaskCommand = useCallback(() => {
    handleStartNewTask();
    return true;
  }, [handleStartNewTask]);
  useHardwareKeyboardCommand("newTask", handleNewTaskCommand);

  const inspectorColumnTargetWidth =
    workspaceInspector !== null && workspaceInspector.active && panes.auxiliaryPaneVisible ? (panes.auxiliaryPaneWidth ?? 0) : 0;
  // Window-level overlays (the Live pill and panel) place themselves inside the selected detail.
  const rootViewport = useAdaptiveViewport();
  useRegisterDetailFrame(
    rootViewport
      ? deriveDetailFrame({
          viewport: rootViewport,
          sidebarVisible: panes.primarySidebarVisible && !workspacePage,
          // Settings, Inbox and Library keep the Android rail without a list.
          railVisible: navigationRailWidth > 0,
          inspectorWidth: inspectorColumnTargetWidth,
        })
      : null,
  );
  const sidebarOverRotates = nativeWorkspace && nativeMetrics?.hasHinge === true && layout.usesSplitView;
  const sidebarInLandscape = baseLayout.primarySidebarOverlaysContent
    ? primarySidebarPinned || primarySidebarPreferredVisible
    : panes.primarySidebarVisible;
  const sidebarInPortrait =
    primarySidebarPinned || (baseLayout.primarySidebarOverlaysContent ? overlaySidebar.visible : isWorkspaceListPath(pathname));
  const sidebarByOrientation = useMemo(
    () => (sidebarOverRotates ? { landscape: sidebarInLandscape, portrait: sidebarInPortrait } : null),
    [sidebarInLandscape, sidebarInPortrait, sidebarOverRotates],
  );
  const contextValue = useMemo(
    () => ({
      layout,
      panes,
      fileInspector,
      primarySidebarSearchQuery,
      startNewTask: handleStartNewTask,
      deferThreadSelectionUntil: threadSelectionDeferral.waitFor,
      selectDetail: handleSelectDetail,
      activateAuxiliaryPaneRole,
      registerWorkspaceInspector,
      setPrimarySidebarSearchQuery,
      showAuxiliaryPane,
      toggleAuxiliaryPane,
      togglePrimarySidebar,
      setPrimarySidebarVisible,
      openWorkspaceTab,
      setAuxiliaryPaneWidth,
      composerKeyboardActive,
      setComposerEditing,
      sidebarByOrientation,
    }),
    [
      layout,
      panes,
      fileInspector,
      primarySidebarSearchQuery,
      handleStartNewTask,
      handleSelectDetail,
      activateAuxiliaryPaneRole,
      registerWorkspaceInspector,
      showAuxiliaryPane,
      toggleAuxiliaryPane,
      togglePrimarySidebar,
      setPrimarySidebarVisible,
      openWorkspaceTab,
      setAuxiliaryPaneWidth,
      composerKeyboardActive,
      sidebarByOrientation,
    ],
  );
  return {
    baseLayout,
    layout,
    panes,
    viewportWidth,
    safeAreaInsets,
    workspace,
    androidSettingsOpen,
    workspacePage,
    compactAndroidRail,
    shouldRenderNavigationRail,
    navigationRailWidth,
    shouldObserveSplitKeyboard,
    setSoftKeyboardVisible,
    workspaceInspector,
    inspectorColumnTargetWidth,
    nativeInspectorFraction,
    setNativeInspectorFraction,
    handleWorkspaceInspectorClosed,
    contextValue,
    navigation,
    primarySidebarSearchQuery,
    setPrimarySidebarSearchQuery,
    setAuxiliaryPaneWidth,
    revealPrimarySidebar,
    handleStartNewTask,
    handleOpenSettings,
    handleSelectThreadRoute,
  };
}

function NativeAdaptiveWorkspaceLayout(props: ContentProps) {
  const core = useAdaptiveWorkspaceCore(props, true, null);
  const nativeInspectorContextValue = useMemo(
    () => ({
      render: core.workspaceInspector?.render,
      visible: core.inspectorColumnTargetWidth > 0,
      widthFraction: core.nativeInspectorFraction,
      setWidthFraction: core.setNativeInspectorFraction,
    }),
    [core.workspaceInspector?.render, core.inspectorColumnTargetWidth, core.nativeInspectorFraction, core.setNativeInspectorFraction],
  );
  return (
    <HomeListOptionsProvider projectGroupingMode={props.projectGroupingMode} savedFilters={props.savedThreadListFilters}>
      <AdaptiveWorkspaceContext value={core.contextValue}>
        <NativeWorkspaceInspectorContext value={nativeInspectorContextValue}>{props.children}</NativeWorkspaceInspectorContext>
      </AdaptiveWorkspaceContext>
    </HomeListOptionsProvider>
  );
}

function ColumnsAdaptiveWorkspaceLayout(props: ContentProps) {
  const usesPresentationHost = use(WorkspacePresentationHostContext);
  const [railOverlay, setRailOverlay] = useState(false);
  // The root layout owns the one fold observer. The workspace spans the window, so window and view
  // coordinates agree. iOS columns keep their own UIKit placement.
  const viewport = useAdaptiveViewport();
  const separatingVerticalFold =
    Platform.OS === "android" && viewport?.axis === "vertical" && viewport.separating ? viewport.hingeBounds : null;
  // A tabletop fold keeps the whole workspace in one half; the detail's safe area shrinks to that half.
  const foldBand = Platform.OS === "android" && viewport ? deriveFoldWorkspaceBand(viewport) : null;
  const legacyHinge = viewport && separatingVerticalFold ? verticalHingeOf(viewport) : null;
  const hingeX = legacyHinge?.x;
  const hingeWidth = legacyHinge?.width;
  // Kept by value so the layout (and the workspace context) only change when the hinge moves.
  const hinge = useMemo(
    () => (hingeX === undefined || hingeWidth === undefined ? null : { x: hingeX, width: hingeWidth }),
    [hingeX, hingeWidth],
  );
  const core = useAdaptiveWorkspaceCore(props, false, hinge);
  const {
    baseLayout, layout, panes, viewportWidth, safeAreaInsets, workspace, androidSettingsOpen, workspacePage,
    compactAndroidRail, shouldRenderNavigationRail, navigationRailWidth, shouldObserveSplitKeyboard,
    setSoftKeyboardVisible, workspaceInspector, inspectorColumnTargetWidth, handleWorkspaceInspectorClosed,
    contextValue, navigation, primarySidebarSearchQuery, setPrimarySidebarSearchQuery, setAuxiliaryPaneWidth,
    revealPrimarySidebar, handleStartNewTask, handleOpenSettings, handleSelectThreadRoute,
  } = core;
  if (railOverlay && !(shouldRenderNavigationRail && navigationRailWidth > 0)) setRailOverlay(false);
  const bandInsets = foldBand ? { ...safeAreaInsets, top: foldBand.safeTop, bottom: foldBand.safeBottom } : null;

  const shouldRenderPrimarySidebar = layout.usesSplitView;
  const activeThread = shouldRenderPrimarySidebar ? parseActiveThreadPath(props.pathname) : null;
  const selectedThreadKey = (() => {
    if (!activeThread?.environmentId || !activeThread?.threadId) return null;
    try {
      return scopedThreadKey(EnvironmentId.make(activeThread.environmentId), ThreadId.make(activeThread.threadId));
    } catch {
      return null;
    }
  })();
  const compactAndroidSettings = Platform.OS === "android" && androidSettingsOpen && !layout.usesSplitView;
  const handleOpenEnvironmentSettings = useCallback(() => openSettings(navigation, "SettingsEnvironments"), [navigation]);
  const handleNewThreadOnBranch = useCallback(
    (thread: EnvironmentThreadShell) =>
      handleSelectThreadRoute({
        draft: {
          requestId: uuidv4(),
          environmentId: String(thread.environmentId),
          projectId: String(thread.projectId),
          branch: thread.branch,
          worktreePath: thread.worktreePath,
        },
      }),
    [handleSelectThreadRoute],
  );
  const handleNewThreadInProject = useCallback(
    (project: EnvironmentProject) =>
      handleSelectThreadRoute({
        draft: { requestId: uuidv4(), environmentId: String(project.environmentId), projectId: String(project.id), title: project.title },
      }),
    [handleSelectThreadRoute],
  );
  const handleSelectThread = useCallback(
    (thread: EnvironmentThreadShell) =>
      handleSelectThreadRoute({ environmentId: String(thread.environmentId), threadId: String(thread.id) }),
    [handleSelectThreadRoute],
  );
  const handleOpenDecisions = useCallback(() => navigation.navigate("Decisions"), [navigation]);

  const splitContentWidth = layout.usesSplitView ? Math.max(0, panes.contentPaneWidth - inspectorColumnTargetWidth) : null;
  const [listPaneSizing, setListPaneSizing] = useState({
    viewportWidth,
    workspacePage,
    sidebarVisible: panes.primarySidebarVisible,
    listPaneTarget: layout.listPaneWidth,
    listPaneFloor: layout.listPaneWidth,
    listPaneCeiling: layout.listPaneWidth,
    revision: 0,
  });
  if (
    Platform.OS === "android" &&
    (listPaneSizing.viewportWidth !== viewportWidth ||
      listPaneSizing.workspacePage !== workspacePage ||
      listPaneSizing.sidebarVisible !== panes.primarySidebarVisible ||
      listPaneSizing.listPaneTarget !== layout.listPaneWidth)
  ) {
    const resizingSidebar =
      listPaneSizing.viewportWidth === viewportWidth &&
      listPaneSizing.workspacePage === workspacePage &&
      listPaneSizing.sidebarVisible &&
      panes.primarySidebarVisible &&
      listPaneSizing.listPaneTarget !== layout.listPaneWidth;
    setListPaneSizing({
      viewportWidth,
      workspacePage,
      sidebarVisible: panes.primarySidebarVisible,
      listPaneTarget: layout.listPaneWidth,
      listPaneFloor: resizingSidebar ? Math.min(listPaneSizing.listPaneFloor ?? 0, layout.listPaneWidth ?? 0) : layout.listPaneWidth,
      listPaneCeiling: resizingSidebar ? Math.max(listPaneSizing.listPaneCeiling ?? 0, layout.listPaneWidth ?? 0) : layout.listPaneWidth,
      revision: listPaneSizing.revision + 1,
    });
  }
  const settleListPane = useCallback((revision: number) => {
    setListPaneSizing((current) =>
      current.revision !== revision ||
      (current.listPaneFloor === current.listPaneTarget && current.listPaneCeiling === current.listPaneTarget)
        ? current
        : { ...current, listPaneFloor: current.listPaneTarget, listPaneCeiling: current.listPaneTarget },
    );
  }, []);
  const contentLeftTarget =
    navigationRailWidth +
    (shouldRenderPrimarySidebar && !workspacePage && panes.primarySidebarVisible
      ? (layout.listPaneWidth ?? 0) + (layout.listPaneGap ?? 0)
      : 0);
  // With the list hidden on a book fold or a spanned dual-screen window, the detail keeps to one side
  // of the hinge (after it when that side is wide enough) instead of laying text across it.
  const hingePlacement = deriveHingeSafeContentPlacement({
    contentStart: contentLeftTarget,
    contentEnd: viewportWidth - inspectorColumnTargetWidth,
    hinge: separatingVerticalFold,
  });
  const contentTargetWidth = hingePlacement ? hingePlacement.width : splitContentWidth;
  const contentAnchoredEnd = hingePlacement ? hingePlacement.anchorEnd : null;
  const [contentAnchor, setContentAnchor] = useState({
    viewportWidth,
    left: contentLeftTarget,
    inspector: inspectorColumnTargetWidth,
    end: false,
  });
  if (
    Platform.OS === "android" &&
    (contentAnchor.viewportWidth !== viewportWidth ||
      contentAnchor.left !== contentLeftTarget ||
      contentAnchor.inspector !== inspectorColumnTargetWidth)
  ) {
    setContentAnchor({
      viewportWidth,
      left: contentLeftTarget,
      inspector: inspectorColumnTargetWidth,
      end: contentAnchor.viewportWidth === viewportWidth && contentAnchor.inspector === inspectorColumnTargetWidth,
    });
  }
  const { railAnimatedStyle, listPaneAnimatedStyle, sidebarAnimatedStyle, renderedInspectorWidth, renderedContentWidth } =
    useWorkspacePaneAnimations({
      nativeWorkspace: false,
      usesSplitView: layout.usesSplitView,
      navigationRailWidth,
      primarySidebarVisible: panes.primarySidebarVisible,
      listPaneWidth: layout.listPaneWidth,
      listPaneGap: layout.listPaneGap,
      listPaneFloor: listPaneSizing.listPaneFloor ?? 0,
      listPaneCeiling: listPaneSizing.listPaneCeiling ?? 0,
      listPaneRevision: listPaneSizing.revision,
      settleListPane,
      viewportWidth,
      workspacePage,
      inspectorColumnTargetWidth,
    });
  const { androidContentSlotStyle, androidNavigatorLimit } = useAndroidContentStyles(
    layout.usesSplitView,
    renderedContentWidth,
    contentTargetWidth,
  );
  const inspectorPathname = workspaceInspector !== null ? props.pathname : "";
  const renderColumns = useCallback(
    (children: ReactNode) => (
      <View
        testID="adaptive-workspace-layout"
        className={Platform.OS === "android" ? "flex-1 flex-row bg-header" : "flex-1 flex-row"}
        style={foldBand ? { paddingTop: foldBand.paddingTop, paddingBottom: foldBand.paddingBottom } : undefined}
      >
        {shouldRenderNavigationRail ? <Animated.View className="shrink self-stretch" style={railAnimatedStyle} /> : null}
        {shouldRenderPrimarySidebar && layout.listPaneWidth !== null ? (
          <Animated.View
            className="self-stretch overflow-hidden android:shrink"
            accessibilityElementsHidden={!panes.primarySidebarVisible}
            collapsable={false}
            importantForAccessibility={panes.primarySidebarVisible ? "auto" : "no-hide-descendants"}
            pointerEvents={panes.primarySidebarVisible ? "auto" : "none"}
            style={[workspacePage ? { position: "absolute", top: foldBand?.paddingTop ?? 0, bottom: foldBand?.paddingBottom ?? 0, left: 0 } : null, sidebarAnimatedStyle]}
          >
            <Animated.View className="flex-1" style={listPaneAnimatedStyle}>
              <RenderErrorBoundary
                renderFallback={(fallback) => (
                  <RenderFailureView
                    {...fallback}
                    title="The sidebar couldn't be displayed"
                    exit={{ label: "Open settings", onPress: handleOpenSettings }}
                  />
                )}
              >
                <AndroidWorkspaceSidebar
                  bots={
                    <MobileBotList
                      showSegments={false}
                      visible={panes.primarySidebarVisible && workspace?.state.selectedTab === "bots"}
                    />
                  }
                  onRequestVisibility={revealPrimarySidebar}
                  selectedPullRequestKey={props.selectedPullRequestKey ?? null}
                >
                  <AndroidSidebarBridge
                    enabled={workspace === null && baseLayout.usesSplitView}
                    primarySidebarVisible={panes.primarySidebarVisible}
                    onStartNewTask={handleStartNewTask}
                    onSelectThreadRoute={handleSelectThreadRoute}
                    width={layout.listPaneWidth}
                    onRequestVisibility={revealPrimarySidebar}
                    selectedThreadKey={selectedThreadKey}
                    onOpenDecisions={handleOpenDecisions}
                    onOpenSettings={handleOpenSettings}
                    onOpenEnvironmentSettings={handleOpenEnvironmentSettings}
                    onNewThreadInProject={handleNewThreadInProject}
                    onNewThreadOnBranch={handleNewThreadOnBranch}
                    onSelectThread={handleSelectThread}
                    onSearchQueryChange={setPrimarySidebarSearchQuery}
                    searchQuery={primarySidebarSearchQuery}
                  />
                </AndroidWorkspaceSidebar>
              </RenderErrorBoundary>
            </Animated.View>
          </Animated.View>
        ) : null}
        <Animated.View
          className={Platform.OS === "android" ? "max-w-full shrink-0 overflow-hidden bg-header" : "flex-1 overflow-hidden bg-screen"}
          style={Platform.OS === "android" ? androidContentSlotStyle : undefined}
          collapsable={false}
        >
          <Animated.View
            collapsable={false}
            style={[
              contentTargetWidth !== null
                ? {
                    flex: 1,
                    width: contentTargetWidth,
                    alignSelf: (contentAnchoredEnd ?? contentAnchor.end) ? "flex-end" : "flex-start",
                  }
                : { flex: 1 },
              Platform.OS === "android" ? androidNavigatorLimit : undefined,
            ]}
          >
            <WorkspaceContentWidthContext value={layout.usesSplitView && Platform.OS !== "android" ? renderedContentWidth : null}>
              <WorkspaceSettledContentWidthContext value={Platform.OS === "android" && layout.usesSplitView ? contentTargetWidth : null}>
                <SafeAreaInsetsContext value={bandInsets ?? safeAreaInsets}>
                  <WorkspaceFoldBandContext value={foldBand}><View className="flex-1">{children}</View></WorkspaceFoldBandContext>
                </SafeAreaInsetsContext>
                {compactAndroidSettings ? (
                  <WorkspaceMuseDock onNewTask={handleStartNewTask} />
                ) : null}
              </WorkspaceSettledContentWidthContext>
            </WorkspaceContentWidthContext>
          </Animated.View>
        </Animated.View>
        {workspaceInspector !== null ? (
          <WorkspaceInspectorPane
            pathname={inspectorPathname}
            renderedInspectorWidth={renderedInspectorWidth}
            active={workspaceInspector.active}
            panes={panes}
            renderInspector={workspaceInspector.render}
            setAuxiliaryPaneWidth={setAuxiliaryPaneWidth}
            onClosed={handleWorkspaceInspectorClosed}
          />
        ) : null}
        {shouldObserveSplitKeyboard ? <AndroidSplitKeyboardObserver onChange={setSoftKeyboardVisible} /> : null}
        {shouldRenderNavigationRail && navigationRailWidth > 0 ? (
          <View
            className="absolute inset-y-0 left-0 overflow-hidden"
            style={[
              railOverlay ? { right: 0 } : { right: viewportWidth - navigationRailWidth, maxWidth: navigationRailWidth },
              foldBand ? { top: foldBand.paddingTop, bottom: foldBand.paddingBottom } : null,
            ]}
          >
            <AndroidWorkspaceNavigation
              onNewThread={handleStartNewTask}
              rail
              compactRail={compactAndroidRail}
              onSelect={revealPrimarySidebar}
              onOverlayChange={setRailOverlay}
            />
          </View>
        ) : null}
      </View>
    ),
    [
      shouldRenderNavigationRail, railAnimatedStyle, shouldRenderPrimarySidebar,
      layout.listPaneWidth, layout.usesSplitView, panes, workspacePage, sidebarAnimatedStyle,
      listPaneAnimatedStyle, handleOpenSettings, workspace, revealPrimarySidebar, props.selectedPullRequestKey,
      baseLayout.usesSplitView, handleStartNewTask, handleSelectThreadRoute, selectedThreadKey,
      handleOpenDecisions, handleOpenEnvironmentSettings, handleNewThreadInProject, handleNewThreadOnBranch,
      handleSelectThread, setPrimarySidebarSearchQuery, primarySidebarSearchQuery, androidContentSlotStyle,
      contentTargetWidth, contentAnchor.end, contentAnchoredEnd, androidNavigatorLimit, renderedContentWidth, safeAreaInsets,
      compactAndroidSettings, workspaceInspector, inspectorPathname, renderedInspectorWidth,
      setAuxiliaryPaneWidth, handleWorkspaceInspectorClosed, shouldObserveSplitKeyboard, setSoftKeyboardVisible,
      navigationRailWidth, railOverlay, viewportWidth, compactAndroidRail, foldBand, bandInsets,
    ],
  );
  return (
    <HomeListOptionsProvider projectGroupingMode={props.projectGroupingMode} savedFilters={props.savedThreadListFilters}>
      <AdaptiveWorkspaceContext.Provider value={contextValue}>
        {usesPresentationHost ? (
          <WorkspaceColumnsRendererContext value={renderColumns}>{props.children}</WorkspaceColumnsRendererContext>
        ) : (
          renderColumns(props.children)
        )}
      </AdaptiveWorkspaceContext.Provider>
    </HomeListOptionsProvider>
  );
}
