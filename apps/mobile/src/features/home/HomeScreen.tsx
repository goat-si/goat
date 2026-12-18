import { TransitionRows } from "../../components/ui/TransitionRows";
import { useEnvironmentHues } from "../threads/useEnvironmentHues";
import { ThreadsTerminalsView, useThreadsTabTerminals } from "../workspace/ThreadsTerminalsView";
import { machineTransportId, threadMachineLabel } from "../fleet/threadMachine";
import { useActiveNewTask } from "../../state/active-new-task";
import { ThreadListSkeleton } from "../../components/ui/ShimmerSkeleton";
import { useAndroidControlSizing } from "../../components/ui/useAndroidControlSizing";
import type { ThreadMoveDestination } from "../threads/threadOrder";
import type { LegendListRef } from "@legendapp/list/react-native";
import { AnimatedLegendList } from "@legendapp/list/reanimated";
import { THREAD_SIDEBAR_ROW_LAYOUT } from "../threads/threadListAnimations";
import {
  type EnvironmentProject,
  type EnvironmentThreadShell,
} from "@goat2/client-runtime/state/shell";
import { noteCacheWriteScrollActivity } from "@goat2/client-runtime/platform";
import { pickableProjectGroups } from "@goat2/client-runtime/state/project-grouping";
import { threadSearchMatchKey } from "@goat2/client-runtime/state/thread-search";
import { type EnvironmentId, type SidebarProjectGroupingMode } from "@goat2/contracts";
import {
  use,
  useDeferredValue,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentProps,
} from "react";
import {
  Platform,
  ScrollView,
  useWindowDimensions,
  View,
  type ScrollViewProps,
  type GestureResponderEvent,
  type NativeScrollEvent,
  type NativeSyntheticEvent,
} from "react-native";
import { NativeScrollViewMarker as ScrollViewMarker } from "../../native/NativeScrollViewMarker";
import { GestureDetector, useNativeGesture } from "react-native-gesture-handler";
import type { SwipeableMethods } from "react-native-gesture-handler/ReanimatedSwipeable";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { cn } from "../../lib/cn";
import { useResumeSafeAnimationActive } from "../../state/use-resume-safe-animation";
import { useAtomValueWhileVisible } from "../../state/use-visible-atom-value";
import {
  resolveThreadListEffectiveNow,
  useVisibleNowIsoMinute,
} from "../../state/use-visible-minute-clock";
import { useSafeGT } from "../../i18n/safeGT";
import {
  ANDROID_READING_MAX_WIDTH,
  deriveCenteredContentHorizontalPadding,
} from "../../lib/layout";
import { EmptyState } from "../../components/ui/EmptyState";
import { FloatingActionButton } from "../../components/ui/FloatingActionButton";
import type { WorkspaceEnvironment, WorkspaceState } from "../../state/workspaceModel";
import type { PullRefreshBinding } from "../../state/use-environment-pull-refresh";
import type { SavedRemoteConnection } from "../../lib/connection";
import { scopedProjectKey, scopedThreadKey } from "../../lib/scopedEntities";
import { markInteractive } from "../../lib/startupMetrics";
import {
  NativePrimaryColumnContext,
  NativeWorkspaceTabActivityContext,
} from "../../native/v5-workspace-context";
import { ThreadListPaneVisibleContext } from "../threads/thread-list-pane-clock";
import { THREAD_LIST_ROW_VIEWABILITY_CONFIG } from "../threads/thread-list-row-visibility";
import { nativeHeaderScrollEdgeEffects } from "../../native/scrollEdgeEffects";
import {
  useNativeColumnLayoutMetrics,
  useNativeLayoutMetrics,
} from "../../native/native-layout-metrics";
import { IOS_NAV_BAR_HEIGHT } from "../../lib/layoutMetrics";
import { useNativeWorkspaceColumnsSupported } from "../../native/NativeWorkspaceColumns";
import { useThreadSearch } from "../../state/queries";
import { requestThreadMessageJump } from "../threads/threadMessageJump";
import { useThreadListSearchMatches } from "../threads/useThreadListSearchMatches";
import { projectSearchScope, usePagedThreadList } from "../threads/usePagedThreadList";
import { useSearchScrollRestoration } from "../workspace/useSearchScrollRestoration";
import { useThreadJumpShortcuts } from "../keyboard/threadKeyboardShortcuts";
import { usePendingThreadOrder } from "../../state/thread-order";
import { threadListEnvironmentsAtom } from "../../state/presentation";
import type { PendingNewTask } from "../../state/use-pending-new-tasks";
import { useQueuedThreadKeys } from "../../state/use-thread-outbox";
import {
  ThreadListV2PendingRow,
  ThreadListV2Row,
  ThreadListV2SectionDivider,
  ThreadListV2SettledShelfHeader,
  ThreadListV2SnoozedShelfHeader,
  ThreadListV2WorkingShelfHeader,
} from "../threads/thread-list-v2-items";
import { ThreadListV2PriorityHeader } from "../threads/thread-list-v2-priority-header";
import { ThreadListBotsFold } from "../threads/ThreadListBotsFold";
import { ThreadListLiveHeads } from "../threads/ThreadListLiveHeads";
import {
  ThreadListV2LaunchGroupRow,
  ThreadListV2LaunchMoreRow,
  ThreadListV2Nested,
  ThreadListV2ShowMoreRow,
} from "../threads/thread-list-v2-group-rows";
import { useThreadRowProviderInstanceResolver } from "../threads/thread-provider-instance";
import { useOpenThreadPullRequests } from "../threads/use-open-thread-pull-requests";
import type { ThreadPrPresentation } from "../../state/thread-pr-presentation";
import {
  threadListV2ListItemsAreEqual,
  type ThreadListV2ListItem,
} from "../threads/threadListV2";
import { useThreadListV2ShelfPreferences } from "../threads/use-thread-list-v2-shelf-preferences";
import type { HomeListFilterMenuEnvironment } from "./home-list-filter-menu";
import {
  buildHomeProjectScopes,
  findHomeProjectScope,
  homeProjectFilterOptions,
  type HomeProjectSortOrder,
} from "./homeThreadList";
import { createSwipeRowActivation } from "./swipe-row-activation";
import { SwipeableScrollGateProvider, useSwipeableScrollGate } from "./thread-swipe-actions";
import { useFabScroll } from "./FabScrollContext";
import { holdLaunchSplashForHomeRows, settleLaunchSplashHomeRows } from "./home-launch-splash";
import { useWorkspaceTabs } from "../workspace/WorkspaceTabsContext";
import { WorkspaceTabHeaderAboveContext } from "../workspace/workspace-tab-header-context";
import { useNativeHeaderHeightContext } from "../../native/headerHeightBridge";
import { useNativeHeaderTopInsetConsumed } from "../../native/NativeHeaderTopInset";
import { ThreadListFilters } from "./ThreadListFilters";
import { DecisionInboxRow } from "../decisions/DecisionInboxRow";
import { useRetryEnvironment } from "../connection/useRetryEnvironment";
import { deriveHomeEmptyState } from "./home-empty-state";

interface HomeScreenProps {
  /** Whether this list is the one on screen; see `useHomeRouteVisible`. Absent means on screen. */
  readonly visible?: boolean;
  /** Only the phone workspace has the terminal launcher and a persistent filter row. */
  readonly onNewTerminal?: (() => void) | undefined;
  readonly projects: ReadonlyArray<EnvironmentProject>;
  readonly threads: ReadonlyArray<EnvironmentThreadShell>;
  readonly pendingTasks: ReadonlyArray<PendingNewTask>;
  readonly catalogState: WorkspaceState;
  readonly savedConnectionsById: Readonly<Record<string, SavedRemoteConnection>>;
  readonly environments: ReadonlyArray<
    HomeListFilterMenuEnvironment & Pick<WorkspaceEnvironment, "connectionState">
  >;
  readonly searchQuery: string;
  readonly selectedEnvironmentId: EnvironmentId | null;
  readonly selectedProjectKey: string | null;
  readonly projectSortOrder: HomeProjectSortOrder;
  readonly projectGroupingMode: SidebarProjectGroupingMode;
  readonly projectOptions?: ReturnType<typeof homeProjectFilterOptions>;
  /** A person's pull on the list checks the connected machines; background sync never shows it. */
  readonly pullRefresh?: PullRefreshBinding | null;
  readonly onSearchQueryChange: (query: string) => void;
  readonly onEnvironmentChange: (environmentId: EnvironmentId | null) => void;
  readonly onProjectChange: (projectKey: string | null) => void;
  readonly onAddConnection: () => void;
  readonly onOpenDecisions: () => void;
  readonly onOpenSettings: () => void;
  readonly onStartNewTask: () => void;
  readonly onSelectThread: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => void;
  readonly onArchiveThread: (thread: EnvironmentThreadShell) => void;
  readonly onDeleteThread: (thread: EnvironmentThreadShell) => void;
  readonly onSettleThread: (thread: EnvironmentThreadShell) => Promise<boolean>;
  readonly onSnoozeThread: (
    thread: EnvironmentThreadShell,
    snoozedUntil: string,
  ) => Promise<boolean>;
  readonly onUnsnoozeThread: (thread: EnvironmentThreadShell) => Promise<boolean>;
  readonly onUnsettleThread: (thread: EnvironmentThreadShell) => void;
  readonly onPinThread: (thread: EnvironmentThreadShell) => Promise<boolean>;
  readonly onUnpinThread: (thread: EnvironmentThreadShell) => Promise<boolean>;
  readonly onSetThreadAutoSettle: (
    thread: EnvironmentThreadShell,
    enabled: boolean,
  ) => Promise<boolean>;
  readonly onMoveThread: (
    thread: EnvironmentThreadShell,
    direction: ThreadMoveDestination,
  ) => Promise<boolean>;
  readonly onRenameThread: (thread: EnvironmentThreadShell) => void;
  readonly onRegenerateThreadTitle: (thread: EnvironmentThreadShell) => Promise<boolean>;
  readonly onMarkThreadUnread: (thread: EnvironmentThreadShell) => void;
  readonly onSelectPendingTask: (pendingTask: PendingNewTask) => void;
  readonly onDeletePendingTask: (pendingTask: PendingNewTask) => void;
  readonly onNewThreadOnBranch: (thread: EnvironmentThreadShell) => void;
  readonly onNewThreadInProject: (project: EnvironmentProject) => void;
}

const ESTIMATED_THREAD_LIST_V2_ROW_HEIGHT = 72;

function ResumeSafeThreadListSkeleton(props: {
  readonly rows: number;
  readonly label: string;
  readonly visible: boolean;
}) {
  const resumeSafeAnimate = useResumeSafeAnimationActive();
  return <ThreadListSkeleton rows={props.rows} label={props.label} animated={props.visible && resumeSafeAnimate} />;
}
// Rows away from the viewport skip their swipe actions (see
// swipe-row-activation), so render further ahead: a fast fling then reaches
// rows that are already built instead of rows still being rebuilt.
const THREAD_LIST_V2_DRAW_DISTANCE = 1_000;

function HomeTopContentSpacer() {
  return <View className="h-4" />;
}

function HomeScrollView(props: ComponentProps<typeof ScrollView>) {
  const primaryColumn = use(NativePrimaryColumnContext);
  if (Platform.OS !== "ios") return <ScrollView {...props} />;

  // Register the scroll view explicitly; layout and header siblings hide it from UIKit.
  return (
    <ScrollViewMarker
      style={{ flex: 1 }}
      scrollEdgeEffects={{
        ...nativeHeaderScrollEdgeEffects(Platform.OS, Platform.Version),
        top: Number.parseInt(String(Platform.Version), 10) >= 27 ? "automatic" : "soft",
      }}
    >
      <ScrollView
        {...props}
        // UIKit's scroll-edge material needs the scroll view's own surface color.
        className={cn(props.className, primaryColumn ? "bg-drawer" : "bg-screen")}
      />
    </ScrollViewMarker>
  );
}

function renderHomeScrollView(props: ScrollViewProps) {
  // FlatList clones this with cells and ref; keep the marker inside their actual ScrollView.
  return <HomeScrollView {...props} />;
}

export function HomeScreen(props: HomeScreenProps) {
  return props.onNewTerminal ? (
    <PhoneThreadsHome {...props} onNewTerminal={props.onNewTerminal} />
  ) : (
    <HomeThreadList {...props} />
  );
}

function PhoneThreadsHome(props: HomeScreenProps & { readonly onNewTerminal: () => void }) {
  const scope = useThreadsTabTerminals(props.selectedEnvironmentId);
  // Commit the pill and dock first. Unmount the old actions while the new list is deferred.
  const settledTerminals = useDeferredValue(scope.toggle.selected);
  const switching = settledTerminals !== scope.toggle.selected;
  const searching = useWorkspaceTabs()?.state.tabs.threads.searchMode !== "resting";
  return (
    <>
      <ThreadListFilters
        gutter={0}
        environments={props.environments}
        projects={props.projectOptions ?? []}
        selectedEnvironmentId={props.selectedEnvironmentId}
        selectedProjectKey={props.selectedProjectKey}
        onEnvironmentChange={props.onEnvironmentChange}
        onProjectChange={props.onProjectChange}
        terminals={searching && !scope.toggle.selected ? undefined : scope.toggle}
      />
      {switching || (scope.toggle.selected && scope.toggle.count === null) ? (
        <TransitionRows />
      ) : scope.toggle.selected ? (
        <ThreadsTerminalsView scope={scope} onNewTerminal={props.onNewTerminal} />
      ) : (
        <HomeThreadList {...props} />
      )}
    </>
  );
}

function HomeThreadList(props: HomeScreenProps) {
  const gt = useSafeGT();
  const usesNativeWorkspaceColumns = useNativeWorkspaceColumnsSupported();
  const workspace = useWorkspaceTabs();
  const [initialScrollOffset] = useState(() => workspace?.getScrollOffset("threads") ?? 0);
  const primaryColumn = use(NativePrimaryColumnContext);
  const tabHeaderAbove = use(WorkspaceTabHeaderAboveContext);
  const topInsetConsumed = useNativeHeaderTopInsetConsumed();
  const usesAndroidSheetChrome = Platform.OS === "android" && !tabHeaderAbove;
  const contentBackground = primaryColumn ? "bg-drawer" : "bg-screen";
  const containerClassName = cn(
    "flex-1",
    usesAndroidSheetChrome ? "bg-header" : contentBackground,
  );
  const columnMetrics = useNativeColumnLayoutMetrics();
  const activeNewTask = useActiveNewTask();
  const selectedThreadKey = activeNewTask ? null : (primaryColumn?.selectedThreadKey ?? null);
  const fullSwipeWidth = primaryColumn && columnMetrics ? columnMetrics.width - 20 : undefined;
  const queuedThreadKeys = useQueuedThreadKeys();
  const openSwipeableRef = useRef<SwipeableMethods | null>(null);
  const homeScrollGesture = useNativeGesture();
  const insets = useSafeAreaInsets();
  const headerHeight = useNativeHeaderHeightContext();
  const { fabClearance } = useAndroidControlSizing();
  const screenMetrics = useNativeLayoutMetrics();
  const contentSideInsets = usesNativeWorkspaceColumns
    ? (columnMetrics ?? screenMetrics)?.safeArea
    : undefined;
  // Wide Android lists need reading-width gutters to clear edges and camera cutouts.
  const { width: windowWidth } = useWindowDimensions();
  const androidListGutter =
    Platform.OS === "android"
      ? deriveCenteredContentHorizontalPadding({
          viewportWidth: windowWidth,
          maxContentWidth: ANDROID_READING_MAX_WIDTH,
          minimumPadding: 0,
        })
      : 0;
  const iosBottomClearance = Math.max(
    columnMetrics?.safeArea.bottom ?? insets.bottom,
    24,
    workspace?.bottomClearance ?? 0,
  );
  const searchEnvironmentIds =
    props.selectedEnvironmentId === null
      ? props.environments
          .filter((environment) => environment.connectionState === "connected")
          .map((environment) => environment.environmentId)
      : props.environments.some(
            (environment) =>
              environment.environmentId === machineTransportId(props.selectedEnvironmentId!) &&
              environment.connectionState === "connected",
          )
        ? [machineTransportId(props.selectedEnvironmentId)]
        : [];
  const handleSwipeableWillOpen = (methods: SwipeableMethods) => {
    if (openSwipeableRef.current !== methods) {
      openSwipeableRef.current?.close();
      openSwipeableRef.current = methods;
    }
  };

  const handleSwipeableClose = (methods: SwipeableMethods) => {
    if (openSwipeableRef.current === methods) {
      openSwipeableRef.current = null;
    }
  };

  const handleScrollBeginDrag = () => {
    openSwipeableRef.current?.close();
  };
  const openThreadPullRequests = useOpenThreadPullRequests();
  const handleOpenThreadPullRequests = (
    thread: EnvironmentThreadShell,
    pr: ThreadPrPresentation,
  ) => {
    openSwipeableRef.current?.close();
    openThreadPullRequests(thread, pr);
  };
  const onFabScroll = useFabScroll();
  const listRef = useRef<LegendListRef>(null);
  const searchMode = workspace?.state.tabs.threads.searchMode;
  const restoredOffset = workspace?.state.tabs.threads.scrollOffset;
  useSearchScrollRestoration(searchMode, () => {
    if (restoredOffset === undefined) return;
    void listRef.current?.scrollToOffset({
      offset: restoredOffset - (Platform.OS === "ios" ? insets.top : 0),
      animated: false,
    });
  });
  const [swipeRowActivation] = useState(createSwipeRowActivation);
  const activateVisibleRows = (rows: ReadonlyArray<ThreadListV2ListItem>) => {
    const state = listRef.current?.getState();
    if (state === undefined || !(state.end >= 0)) return;
    swipeRowActivation.activate(
      rows.slice(Math.max(0, state.start - 2), state.end + 3).map((row) => row.key),
    );
  };
  // Status-bar, accessibility and programmatic scrolls bypass the gate; activate visible rows after settling.
  const activationTimerRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(activationTimerRef.current), []);
  const handleListScroll = (event: NativeSyntheticEvent<NativeScrollEvent>) => {
    noteCacheWriteScrollActivity();
    onFabScroll?.(event);
    if (workspace)
      workspace.recordScrollOffset(
        "threads",
        Math.max(0, event.nativeEvent.contentOffset.y + (Platform.OS === "ios" ? insets.top : 0)),
      );
    clearTimeout(activationTimerRef.current);
    activationTimerRef.current = setTimeout(
      () => activateVisibleRows(listRef.current?.getState().data ?? []),
      200,
    );
  };
  const trackListTouches = (event: GestureResponderEvent, started: boolean) => {
    const { changedTouches, touches } = event.nativeEvent;
    swipeRowActivation.trackTouches(
      started ? changedTouches.map((touch) => String(touch.identifier)) : [],
      touches.map((touch) => String(touch.identifier)),
    );
  };
  const { swipeEnabled, scrollGateHandlers } = useSwipeableScrollGate({
    onScroll: handleListScroll,
    onScrollBeginDrag: handleScrollBeginDrag,
  });

  const { projects, selectedEnvironmentId, projectGroupingMode } = props;
  const projectScopes = useMemo(
    () =>
      buildHomeProjectScopes({
        projects,
        environmentId:
          selectedEnvironmentId === null ? null : machineTransportId(selectedEnvironmentId),
        projectGroupingMode,
      }),
    [projects, selectedEnvironmentId, projectGroupingMode],
  );
  const hasSearchQuery = props.searchQuery.trim().length > 0;
  const projectByKey = useMemo(() => {
    const map = new Map<string, EnvironmentProject>();
    for (const project of props.projects) {
      map.set(scopedProjectKey(project.environmentId, project.id), project);
    }
    return map;
  }, [props.projects]);

  const v2ProjectScopeKey = props.selectedProjectKey;
  // An archived project's filter reads as all projects, matching the filter menu.
  const v2ScopedProjectGroup = findHomeProjectScope(
    pickableProjectGroups(projectScopes),
    v2ProjectScopeKey,
  );
  const threadSearch = useThreadSearch(
    searchEnvironmentIds,
    props.searchQuery,
    projectSearchScope(v2ScopedProjectGroup?.projectRefs),
  );
  const threadSearchMatchByKey = useThreadListSearchMatches(props.threads, threadSearch);
  const v2ProjectTitleByProjectKey = useMemo(
    () =>
      new Map(
        projectScopes.flatMap((scope) =>
          scope.projectRefs.map(
            (projectRef) =>
              [
                scopedProjectKey(projectRef.environmentId, projectRef.projectId),
                scope.title,
              ] as const,
          ),
        ),
      ),
    [projectScopes],
  );
  const handleSettleThread = props.onSettleThread;
  const handleSnoozeThread = props.onSnoozeThread;
  const handleUnsnoozeThread = props.onUnsnoozeThread;
  const handlePinThread = props.onPinThread;
  const handleMoveThread = props.onMoveThread;
  const handleUnpinThread = props.onUnpinThread;
  const handleSetThreadAutoSettle = props.onSetThreadAutoSettle;
  const handleRegenerateThreadTitle = props.onRegenerateThreadTitle;
  const handleRenameThread = props.onRenameThread;
  const handleDeleteThread = props.onDeleteThread;
  const handleUnsettleThread = props.onUnsettleThread;
  const {
    loaded: shelfPreferencesLoaded,
    settledShelfExpanded,
    snoozedShelfExpanded,
    workingShelfEnabled,
    workingShelfExpanded,
    toggleSettledShelf,
    toggleSnoozedShelf,
    toggleWorkingShelf,
  } = useThreadListV2ShelfPreferences();
  const [snoozeWakeTick, bumpSnoozeWakeTick] = useState(0);
  const [snoozeWakeFloorIso, setSnoozeWakeFloorIso] = useState<string | null>(null);
  const tabActive = use(NativeWorkspaceTabActivityContext)?.active ?? true;
  const paneVisible =
    primaryColumn !== null ? tabActive && primaryColumn.presented : props.visible !== false;
  // Ticks only while the list is on screen and foregrounded; catches up cross-minute ticks on afterPaint.
  const nowMinute = useVisibleNowIsoMinute(paneVisible);
  const deferredNow = useDeferredValue(nowMinute);
  const effectiveNow = resolveThreadListEffectiveNow(deferredNow, snoozeWakeFloorIso);
  const environmentHues = useEnvironmentHues();
  const listEnvironments = useAtomValueWhileVisible(threadListEnvironmentsAtom, paneVisible);
  const {
    providersByEnvironmentId,
    machineByEnvironmentId,
    settlementEnvironmentIds,
    snoozeEnvironmentIds,
    snoozePresetsByEnvironmentId,
    pinningEnvironmentIds,
    autoSettleOptOutEnvironmentIds,
    pinReorderEnvironmentIds,
    activeReorderEnvironmentIds,
    titleRegenerationEnvironmentIds,
    forkWorkspaceEnvironmentIds,
  } = listEnvironments;
  const resolveProviderInstance = useThreadRowProviderInstanceResolver(providersByEnvironmentId);
  const pendingOrder = usePendingThreadOrder();
  const {
    layout: threadListV2Layout,
    items: threadListV2Items,
    contentOnlyThreadKeys,
    paging,
    priorityRead,
    launchGroups,
  } = usePagedThreadList({
    threads: props.threads,
    pendingTasks: props.pendingTasks,
    environmentId: props.selectedEnvironmentId,
    projectRefs: v2ScopedProjectGroup === null ? null : v2ScopedProjectGroup.projectRefs,
    searchQuery: props.searchQuery,
    searchMatches: threadSearchMatchByKey,
    settlementEnvironmentIds,
    snoozeEnvironmentIds,
    pinReorderEnvironmentIds,
    activeReorderEnvironmentIds,
    queuedThreadKeys,
    connected: searchEnvironmentIds,
    projectKey: v2ScopedProjectGroup?.key ?? null,
    visible: paneVisible,
    now: effectiveNow,
    pendingOrder,
    shelfPreferencesLoaded,
    workingShelfEnabled,
    workingShelfExpanded,
    snoozedShelfExpanded,
    settledShelfExpanded,
    selectedThreadKey,
  });
  const nextSnoozeWakeAt = threadListV2Layout.nextSnoozeWakeAt;
  useEffect(() => {
    if (!paneVisible || nextSnoozeWakeAt === null) return;
    const wakeAtMs = Date.parse(nextSnoozeWakeAt);
    if (Number.isNaN(wakeAtMs)) return;
    const delayMs = Math.min(Math.max(0, wakeAtMs - Date.now()) + 50, 2_147_483_647);
    const id = setTimeout(() => {
      // Advance past exact wall-clock wake time so mid-minute duration snoozes unsnooze immediately
      // instead of spinning at 50 ms against a floored minute clock.
      setSnoozeWakeFloorIso(new Date().toISOString());
      bumpSnoozeWakeTick((tick) => tick + 1);
    }, delayMs);
    return () => clearTimeout(id);
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- snoozeWakeTick re-arms clamped timers even when the wake date exceeds 32-bit setTimeout and stays unchanged.
  }, [paneVisible, nextSnoozeWakeAt, snoozeWakeTick]);
  // Called as `props.onSelectThread(...)`, the compiler would cache this handler on the whole
  // props object, which is new on every render of Home's parent.
  const { onSelectThread } = props;
  // A row listed for a message match opens the thread at that message, by
  // tap or by shortcut.
  const selectThread = (thread: EnvironmentThreadShell) => {
    const key = threadSearchMatchKey({ environmentId: thread.environmentId, threadId: thread.id });
    const messageId = contentOnlyThreadKeys.has(key)
      ? threadSearchMatchByKey.get(key)?.messageId
      : undefined;
    if (messageId) {
      requestThreadMessageJump(scopedThreadKey(thread.environmentId, thread.id), messageId);
    }
    onSelectThread(thread);
  };
  useThreadJumpShortcuts(threadListV2Items, selectThread);
  useEffect(() => {
    if (swipeEnabled) activateVisibleRows(threadListV2Items);
  }, [activateVisibleRows, swipeEnabled, threadListV2Items]);

  const renderV2Item = ({ item }: { readonly item: ThreadListV2ListItem }) => {
    if (item.type === "v2-pending") {
      const pendingScopeKey = scopedProjectKey(
        item.pendingTask.environmentId,
        item.pendingTask.projectId,
      );
      return (
        <ThreadListV2PendingRow
          pane={primaryColumn ? "sidebar" : "screen"}
          pendingTask={item.pendingTask}
          selected={
            activeNewTask?.pendingKey === item.pendingTask.key ||
            (item.pendingTask.kind === "pending" &&
              scopedThreadKey(item.pendingTask.environmentId, item.pendingTask.message.threadId) ===
                selectedThreadKey)
          }
          project={projectByKey.get(pendingScopeKey) ?? null}
          projectTitle={v2ProjectTitleByProjectKey.get(pendingScopeKey)}
          environmentLabel={
            Object.keys(props.savedConnectionsById).length > 1
              ? (props.savedConnectionsById[item.pendingTask.environmentId]?.environmentLabel ??
                null)
              : null
          }
          environmentHue={environmentHues.get(item.pendingTask.environmentId)}
          environmentMachine={machineByEnvironmentId.get(item.pendingTask.environmentId)}
          showPendingDivider={item.showPendingDivider}
          showTrailingDivider={item.showTrailingDivider}
          onSelectPendingTask={props.onSelectPendingTask}
          onDeletePendingTask={props.onDeletePendingTask}
          fullSwipeWidth={fullSwipeWidth}
          onSwipeableClose={handleSwipeableClose}
          onSwipeableWillOpen={handleSwipeableWillOpen}
          simultaneousSwipeGesture={homeScrollGesture}
          activationKey={item.key}
        />
      );
    }
    if (item.type === "v2-priority-header") {
      return (
        <ThreadListV2PriorityHeader
          rows={item.rows}
          foldedUnseen={item.foldedUnseen}
          pane={primaryColumn ? "sidebar" : "screen"}
          onRelease={priorityRead.release}
          onRestore={priorityRead.restore}
        />
      );
    }
    if (item.type === "v2-threads-header") {
      return (
        <ThreadListV2SectionDivider
          label={gt("Threads")}
          pane={primaryColumn ? "sidebar" : "screen"}
        />
      );
    }
    if (item.type === "v2-working-shelf") {
      return (
        <ThreadListV2WorkingShelfHeader
          count={item.count}
          disabled={item.disabled}
          expanded={item.expanded}
          onToggle={toggleWorkingShelf}
        />
      );
    }
    if (item.type === "v2-snoozed-shelf") {
      return (
        <ThreadListV2SnoozedShelfHeader
          count={item.count}
          disabled={item.disabled}
          expanded={item.expanded}
          onToggle={toggleSnoozedShelf}
        />
      );
    }
    if (item.type === "v2-settled-shelf") {
      return (
        <ThreadListV2SettledShelfHeader
          count={item.count}
          disabled={item.disabled}
          expanded={item.expanded}
          onToggle={() => {
            if (settledShelfExpanded) paging.reset();
            toggleSettledShelf();
          }}
        />
      );
    }
    if (item.type === "v2-launch-group") {
      return (
        <ThreadListV2LaunchGroupRow
          pane={primaryColumn ? "sidebar" : "screen"}
          parentKey={item.parentKey}
          depth={item.depth}
          label={item.label}
          states={item.states}
          expanded={item.expanded}
          disabled={item.disabled}
          onToggle={launchGroups.toggle}
        />
      );
    }
    if (item.type === "v2-launch-more") {
      return (
        <ThreadListV2LaunchMoreRow
          pane={primaryColumn ? "sidebar" : "screen"}
          parentKey={item.parentKey}
          depth={item.depth}
          hidden={item.hidden}
          onShowAll={launchGroups.showAll}
        />
      );
    }
    const thread = item.item.thread;
    return (
      <ThreadListV2Nested depth={item.item.depth ?? 0} rowKey={item.key}>
        <ThreadListV2Row
          pane={primaryColumn ? "sidebar" : "screen"}
          selected={scopedThreadKey(thread.environmentId, thread.id) === selectedThreadKey}
          fullSwipeWidth={fullSwipeWidth}
          onNewThreadOnBranch={props.onNewThreadOnBranch}
          thread={thread}
          variant={item.item.variant}
          depth={item.item.depth ?? 0}
          hasQueuedMessages={item.hasQueuedMessages}
          snoozed={item.item.snoozed}
          pinned={item.item.pinned}
          wokeAt={item.item.wokeAt}
          lift={item.item.lift}
          snoozePresetMinute={item.snoozePresetMinute ?? ""}
          snoozeWakeLabelText={item.snoozeWakeLabelText}
          timeLabel={item.timeLabel}
          showTrailingDivider={item.showTrailingDivider}
          project={
            projectByKey.get(scopedProjectKey(thread.environmentId, thread.projectId)) ?? null
          }
          providerInstance={resolveProviderInstance(thread)}
          providers={providersByEnvironmentId.get(thread.environmentId)}
          environmentLabel={threadMachineLabel(
            thread,
            Object.keys(props.savedConnectionsById).length > 1
              ? (props.savedConnectionsById[thread.environmentId]?.environmentLabel ?? null)
              : null,
          )}
          environmentHue={environmentHues.get(thread.environmentId)}
          environmentMachine={
            thread.source.remoteMachine
              ? undefined
              : machineByEnvironmentId.get(thread.environmentId)
          }
          searchMatch={
            // Only rows listed for their messages show one and open at it.
            contentOnlyThreadKeys.has(
              threadSearchMatchKey({ environmentId: thread.environmentId, threadId: thread.id }),
            )
              ? threadSearchMatchByKey.get(
                  threadSearchMatchKey({
                    environmentId: thread.environmentId,
                    threadId: thread.id,
                  }),
                )
              : undefined
          }
          searchQuery={threadSearch.query}
          onSelectThread={selectThread}
          onOpenThreadPullRequests={handleOpenThreadPullRequests}
          onDeleteThread={handleDeleteThread}
          onArchiveThread={props.onArchiveThread}
          onRenameThread={handleRenameThread}
          onRegenerateThreadTitle={handleRegenerateThreadTitle}
          onMarkThreadUnread={props.onMarkThreadUnread}
          titleRegenerationSupported={titleRegenerationEnvironmentIds.has(thread.environmentId)}
          forkWorkspaceSupported={forkWorkspaceEnvironmentIds.has(thread.environmentId)}
          settlementSupported={settlementEnvironmentIds.has(thread.environmentId)}
          onSettleThread={handleSettleThread}
          snoozeSupported={snoozeEnvironmentIds.has(thread.environmentId)}
          snoozePresets={snoozePresetsByEnvironmentId.get(thread.environmentId)}
          pinningSupported={pinningEnvironmentIds.has(thread.environmentId)}
          autoSettleOptOutSupported={autoSettleOptOutEnvironmentIds.has(thread.environmentId)}
          reorderSupported={
            item.item.pinned
              ? pinReorderEnvironmentIds.has(thread.environmentId)
              : !workingShelfEnabled && activeReorderEnvironmentIds.has(thread.environmentId)
          }
          canMoveUp={item.canMoveUp}
          canMoveDown={item.canMoveDown}
          onSnoozeThread={handleSnoozeThread}
          onUnsnoozeThread={handleUnsnoozeThread}
          onUnsettleThread={handleUnsettleThread}
          onPinThread={handlePinThread}
          onUnpinThread={handleUnpinThread}
          onSetThreadAutoSettle={handleSetThreadAutoSettle}
          onMoveThread={handleMoveThread}
          onSwipeableClose={handleSwipeableClose}
          onSwipeableWillOpen={handleSwipeableWillOpen}
          simultaneousSwipeGesture={homeScrollGesture}
          activationKey={item.key}
        />
      </ThreadListV2Nested>
    );
  };
  const v2KeyExtractor = (item: ThreadListV2ListItem) => item.key;

  // extraData changes invalidate every visible row; put the minute clock on items to limit updates.
  const v2ExtraData = useMemo(
    () => ({
      activeNewTask,
      projectByKey,
      projectTitleByProjectKey: v2ProjectTitleByProjectKey,
      listEnvironments,
      environmentHues,
      savedConnectionsById: props.savedConnectionsById,
      searchQuery: props.searchQuery,
      selectedThreadKey,
      threadSearchMatchByKey,
      workingShelfEnabled,
    }),
    [
      activeNewTask,
      projectByKey,
      v2ProjectTitleByProjectKey,
      listEnvironments,
      environmentHues,
      props.savedConnectionsById,
      props.searchQuery,
      selectedThreadKey,
      threadSearchMatchByKey,
      workingShelfEnabled,
    ],
  );
  // Bots' running coding work, which can exist when no row is listed (a bot's child thread), heads the list. Other
  // machines' live threads with no shell loaded here (#4502 live heads; they carry no project, so a project filter hides
  // them) follow the list, so Priority stays first.
  const pane = primaryColumn ? "sidebar" : "screen";
  const botsFold = hasSearchQuery ? null : (
    <ThreadListBotsFold visible={paneVisible} pane={pane} onSelectThread={onSelectThread} />
  );
  const otherMachines =
    hasSearchQuery || v2ScopedProjectGroup !== null ? null : (
      <ThreadListLiveHeads visible={paneVisible} pane={pane} threads={props.threads} selectedEnvironmentId={props.selectedEnvironmentId} onSelectThread={onSelectThread} />
    );
  const projectOptions = useMemo(
    () => props.projectOptions ?? homeProjectFilterOptions(projectScopes, props.threads),
    [props.projectOptions, projectScopes, props.threads],
  );

  const hasAnyThreads =
    props.threads.some((thread) => thread.archivedAt === null) ||
    props.pendingTasks.length > 0 ||
    threadListV2Layout.settledCount > 0 || paging.more !== null;
  // A hidden list gets no layout, so it never reports its rows as laid out.
  const hasRowsToLayOut = props.visible !== false && hasAnyThreads && threadListV2Items.length > 0;
  // oxlint-disable-next-line goat/react-effect-budget -- holds the native launch splash, which is outside React, until the rows are gone or this list unmounts; a layout effect runs before the splash hides in this commit
  useLayoutEffect(() => {
    return hasRowsToLayOut ? holdLaunchSplashForHomeRows() : undefined;
  }, [hasRowsToLayOut]);
  // oxlint-disable-next-line goat/react-effect-budget -- records genuine interactive shell commit when Home renders without pending list layout
  useEffect(() => {
    if (props.visible === false || hasRowsToLayOut) return;
    markInteractive({ source: "home-shell-commit" });
  }, [props.visible, hasRowsToLayOut]);
  const selectedEnvironmentLabel =
    props.selectedEnvironmentId === null
      ? null
      : (props.savedConnectionsById[props.selectedEnvironmentId]?.environmentLabel ??
        "this environment");
  const emptyState = deriveHomeEmptyState(props.catalogState, props.projects.length, gt);
  const retryEnvironment = useRetryEnvironment();
  const handleEmptyStateRetry = () => {
    const failedIds = props.environments
      .filter(
        (environment) =>
          environment.connectionState === "error" || environment.connectionState === "offline",
      )
      .map((environment) => environment.environmentId);
    const retryIds =
      failedIds.length > 0
        ? failedIds
        : props.environments.map((environment) => environment.environmentId);
    if (retryIds.length === 0) {
      props.onAddConnection();
      return;
    }
    for (const environmentId of retryIds) {
      void retryEnvironment(environmentId);
    }
  };
  const emptyAction =
    emptyState.actionKind === "pair"
      ? { label: gt("Scan QR code"), icon: "qrcode.viewfinder" as const, onPress: props.onAddConnection }
      : emptyState.actionKind === "manage-machines"
        ? { label: gt("Change hub"), icon: "plus" as const, onPress: props.onAddConnection }
        : emptyState.actionKind === "retry"
          ? { label: gt("Retry"), icon: "arrow.clockwise" as const, onPress: handleEmptyStateRetry }
          : emptyState.actionKind === "new-thread"
            ? { label: gt("New thread"), icon: "square.and.pencil" as const, onPress: props.onStartNewTask }
            : null;

  if (!hasAnyThreads) {
    return (
      <View className={containerClassName}>
        <View
          className={cn(
            "flex-1",
            contentBackground,
            usesAndroidSheetChrome && "overflow-hidden rounded-t-[28px]",
          )}
          style={{
            paddingBottom:
              Platform.OS === "ios"
                ? iosBottomClearance
                : tabHeaderAbove && workspace && workspace.bottomClearance > 0
                  ? workspace.bottomClearance
                  : Math.max(insets.bottom, 24),
            paddingTop:
              Platform.OS === "ios" && !tabHeaderAbove && !topInsetConsumed
                ? (columnMetrics?.safeArea.top ?? headerHeight ?? insets.top + IOS_NAV_BAR_HEIGHT)
                : 0,
            paddingLeft: (emptyState.showSkeleton ? 0 : 32) + (contentSideInsets?.left ?? 0),
            paddingRight: (emptyState.showSkeleton ? 0 : 32) + (contentSideInsets?.right ?? 0),
          }}
        >
          {workspace === null ? <DecisionInboxRow onPress={props.onOpenDecisions} /> : null}
          {botsFold}
          {otherMachines}
          {emptyState.showSkeleton ? (
            <View className="flex-1 pt-2">
              <ResumeSafeThreadListSkeleton rows={6} label={emptyState.title} visible={paneVisible} />
            </View>
          ) : (
            <View className="flex-1 items-center justify-center">
              <View className="w-full max-w-[430px]">
                <EmptyState
                  title={emptyState.title}
                  detail={emptyState.detail}
                  actionLabel={emptyAction?.label}
                  onAction={emptyAction?.onPress}
                  action={
                    usesAndroidSheetChrome && emptyAction ? (
                      <FloatingActionButton
                        label={emptyAction.label}
                        icon={emptyAction.icon}
                        variant="extended"
                        tone="primary"
                        onPress={emptyAction.onPress}
                      />
                    ) : undefined
                  }
                  variant="plain"
                />
              </View>
            </View>
          )}
        </View>
      </View>
    );
  }

  const listHeader =
    Platform.OS === "ios" || tabHeaderAbove ? undefined : <HomeTopContentSpacer />;

  // WorkspaceConnectionTitle in the home/tab header owns the single sync and connection status
  // indicator, matching GOAT 1 mobile (v1 apps/mobile/src/features/home/HomeScreen.tsx:770-785).
  const threadFilters = workspace && !props.onNewTerminal ? (
    <ThreadListFilters
      gutter={primaryColumn ? 8 : 0}
      environments={props.environments}
      projects={projectOptions}
      selectedEnvironmentId={props.selectedEnvironmentId}
      selectedProjectKey={props.selectedProjectKey}
      onEnvironmentChange={props.onEnvironmentChange}
      onProjectChange={props.onProjectChange}
    />
  ) : null;

  const v2ListHeader = (
    <>
      {listHeader}
      {threadFilters}
      {workspace === null ? <DecisionInboxRow onPress={props.onOpenDecisions} /> : null}
      {botsFold}
    </>
  );

  const v2ListEmpty =
    hasSearchQuery && paging.failed ? null :
    hasSearchQuery && (threadSearch.isPending || paging.loading) ? (
      <EmptyState
        title={gt("Searching thread messages…")}
        detail={gt("Looking for \"{query}\" in messages.", { query: props.searchQuery })}
        variant="plain"
      />
    ) : hasSearchQuery && threadSearch.failed ? (
      <EmptyState
        title={gt("Search failed")}
        detail={gt(
          "Couldn't search messages for \"{query}\". Change the search to try again.",
          { query: props.searchQuery },
        )}
        variant="plain"
      />
    ) : hasSearchQuery ? (
      <EmptyState
        title={gt("No results")}
        detail={gt("No threads matching \"{query}\".", { query: props.searchQuery })}
        variant="plain"
      />
    ) : v2ScopedProjectGroup !== null ? (
      <EmptyState
        title={gt("No threads in {scope}", { scope: v2ScopedProjectGroup.title })}
        detail={gt("Choose another project or create a new task.")}
        variant="plain"
      />
    ) : selectedEnvironmentLabel ? (
      <EmptyState
        title={gt("No threads in {scope}", { scope: selectedEnvironmentLabel })}
        detail={gt("Choose another environment or create a new task.")}
        variant="plain"
      />
    ) : (
      <EmptyState
        title={gt("No threads yet")}
        detail={gt("Start a thread and an agent gets to work on one of your machines.")}
        actionLabel={gt("New thread")}
        onAction={props.onStartNewTask}
        variant="plain"
      />
    );

  if (Platform.OS === "android" && threadListV2Items.length === 0 && !paging.more) {
    return (
      <View className={containerClassName}>
        <View
          className={cn(
            "flex-1 px-4",
            contentBackground,
            usesAndroidSheetChrome && "overflow-hidden rounded-t-[28px]",
          )}
          style={{
            paddingBottom:
              tabHeaderAbove && workspace && workspace.bottomClearance > 0
                ? workspace.bottomClearance
                : insets.bottom,
          }}
        >
          {listHeader}
          {threadFilters}
          {workspace === null ? <DecisionInboxRow onPress={props.onOpenDecisions} /> : null}
          {botsFold}
          {otherMachines}
          <View className="flex-1 items-center justify-center">{v2ListEmpty}</View>
        </View>
      </View>
    );
  }

  return (
    <View className={containerClassName}>
      <View
        className={
          usesAndroidSheetChrome
            ? "flex-1 overflow-hidden rounded-t-[28px] bg-screen"
            : cn("flex-1", contentBackground)
        }
      >
        <SwipeableScrollGateProvider
          listAnimatesLayout
          enabled={swipeEnabled}
          activation={swipeRowActivation}
        >
          {/* Stop 1Hz duration timers when the list tab or column is hidden. */}
          <ThreadListPaneVisibleContext value={paneVisible}>
            <GestureDetector gesture={homeScrollGesture}>
              <AnimatedLegendList
                itemLayoutAnimation={THREAD_SIDEBAR_ROW_LAYOUT}
                ref={listRef}
                onLoad={() => {
                  settleLaunchSplashHomeRows();
                  markInteractive({ source: "home-list-load" });
                  activateVisibleRows(threadListV2Items);
                }}
                onTouchStart={(event) => trackListTouches(event, true)}
                onTouchEnd={(event) => trackListTouches(event, false)}
                onTouchCancel={(event) => trackListTouches(event, false)}
                renderScrollComponent={Platform.OS === "ios" ? renderHomeScrollView : undefined}
                {...(props.pullRefresh
                  ? {
                      refreshing: props.pullRefresh.refreshing,
                      onRefresh: props.pullRefresh.onRefresh,
                      // The top edge must stretch for a pull to start, even when the rows fit on screen.
                      alwaysBounceVertical: true,
                    }
                  : {})}
                data={threadListV2Items}
                renderItem={renderV2Item}
                keyExtractor={v2KeyExtractor}
                getItemType={(item) => item.type}
                itemsAreEqual={threadListV2ListItemsAreEqual}
                estimatedItemSize={ESTIMATED_THREAD_LIST_V2_ROW_HEIGHT}
                drawDistance={THREAD_LIST_V2_DRAW_DISTANCE}
                viewabilityConfig={THREAD_LIST_ROW_VIEWABILITY_CONFIG}
                recycleItems
                extraData={v2ExtraData}
                ListHeaderComponent={v2ListHeader}
                ListFooterComponent={
                  <>
                    {paging.more || paging.less ? (
                      <ThreadListV2ShowMoreRow paging={paging} />
                    ) : null}
                    {otherMachines}
                  </>
                }
                ListEmptyComponent={v2ListEmpty}
                style={{ flex: 1 }}
                automaticallyAdjustsScrollIndicatorInsets={Platform.OS === "ios"}
                // UIKit owns the bar's inset, so a minimizing bar and a resized column move
                // the list in the same frame as the bar.
                contentInsetAdjustmentBehavior="automatic"
                contentInsetStartAdjustment={Platform.OS === "ios" ? insets.top : 0}
                // Programmatic offsets need to account for the automatic bar inset.
                scrollToOverflowEnabled
                initialScrollOffset={
                  initialScrollOffset > 0
                    ? initialScrollOffset - (Platform.OS === "ios" ? insets.top : 0)
                    : undefined
                }
                showsVerticalScrollIndicator={false}
                keyboardDismissMode="on-drag"
                keyboardShouldPersistTaps="handled"
                {...scrollGateHandlers}
                scrollEventThrottle={16}
                contentContainerStyle={{
                  paddingLeft:
                    (contentSideInsets?.left ?? 0) + (primaryColumn ? 8 : 0) + androidListGutter,
                  paddingRight:
                    (contentSideInsets?.right ?? 0) + (primaryColumn ? 8 : 0) + androidListGutter,
                  paddingBottom:
                    Platform.OS === "ios"
                      ? iosBottomClearance - (columnMetrics?.safeArea.bottom ?? insets.bottom)
                      : (workspace?.bottomClearance ??
                        Math.max(insets.bottom, 16) +
                          (Platform.OS === "android" ? fabClearance : 88)),
                }}
              />
            </GestureDetector>
          </ThreadListPaneVisibleContext>
        </SwipeableScrollGateProvider>
      </View>
    </View>
  );
}
