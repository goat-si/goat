import { uuidv4 } from "../../lib/uuid";
import { ThreadUndoNotice } from "./ThreadUndoNotice";
import { homeListFilterEnvironments } from "./home-list-filter-menu";
import { Toolbar } from "../../components/ui/Toolbar";
import { use } from "react";
import {
  NativePrimaryColumnContext,
  NativeWorkspaceTabActivityContext,
} from "../../native/v5-workspace-context";
import { useNavigation } from "@react-navigation/native";
import { useCallback, useEffect, useMemo, useState } from "react";
import { Platform, useWindowDimensions } from "react-native";

import type { EnvironmentThreadShell } from "@goat/client-runtime/state/shell";
import { resolveScratchProjectScopeKey } from "@goat/client-runtime/state/project-grouping";

import { NativeStackScreenOptions } from "../../native/StackHeader";
import { useProjects } from "../../state/entities";
import { steadyNavigationThreadShellsAtom } from "../../state/threads";
import { useLaunchingThreads, usePendingNewTasks } from "../../state/use-pending-new-tasks";
import { useWorkspaceState } from "../../state/workspace";
import { useSavedRemoteConnections } from "../../state/use-remote-environment-registry";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";
import { useDeviceType, useNativeColumnLayoutMetrics } from "../../native/native-layout-metrics";
import { WorkspaceEmptyDetail } from "../layout/WorkspaceEmptyDetail";
import { AndroidScreenHeader } from "../../components/ui/AndroidScreenHeader";
import { checkForAppUpdateOnLaunch, startAppUpdateForegroundRecheck } from "../updates/app-updates";
import { AndroidHomeFabLayout } from "./AndroidHomeFab";
import { HomeScreen } from "./HomeScreen";
import { HomeHeader } from "./HomeHeader";
import { useHomeListOptions } from "./home-list-options";
import { useAtomValueWhileVisible, useHomeRouteVisibility } from "./home-route-visibility";
import { buildHomeProjectScopes, homeProjectFilterOptions } from "./homeThreadList";
import { usePendingTaskListActions } from "./usePendingTaskListActions";
import { useThreadListActions } from "./useThreadListActions";
import { getConnectionAwareBrandHeaderOptions } from "./WorkspaceConnectionTitle";
import { MobileBotList } from "../goat-bot/MobileBotList";
import { useMobileGoatBotModeButton } from "../goat-bot/useMobileGoatBotHomeMode";
import { useMobileGoatBotModelMenu } from "../goat-bot/useMobileGoatBotModel";
import { GoatBotModelAndroidMenu } from "../goat-bot/GoatBotModelAndroidMenu";
import { useWorkspaceTabs } from "../workspace/WorkspaceTabsContext";
import { openSettings } from "../settings/settings-navigation";
import { useSelectWorkspaceTab } from "../workspace/useSelectWorkspaceTab";
import { useSelectWorkspaceDetail } from "../workspace/useSelectWorkspaceDetail";

function SplitViewEmptyDetail(props: {
  readonly botMode: ReturnType<typeof useMobileGoatBotModeButton>["mode"];
  readonly hasConnections: boolean;
  readonly primarySidebarVisible: boolean;
  readonly onAddConnection: () => void;
  readonly onOpenNotes: () => void;
  readonly onStartNewTask: () => void;
}) {
  const botModel = useMobileGoatBotModelMenu();
  return (
    <>
      <NativeStackScreenOptions
        options={
          Platform.OS === "android"
            ? { headerShown: false }
            : {
                title: props.botMode === "bot" ? "GOAT Bot" : "",
                headerTitle: props.botMode === "bot" ? "GOAT Bot" : "",
                unstable_headerLeftItems: () => [],
                headerSearchBarOptions: undefined,
                unstable_headerRightItems: () => [],
                unstable_headerToolbarItems: () => [],
              }
        }
      />
      {Platform.OS === "ios" ? (
        <Toolbar placement="left">
          <Toolbar.Button
            accessibilityLabel="Open notes"
            icon="doc.text"
            onPress={props.onOpenNotes}
          />
          {props.botMode === "bot" && botModel ? (
            <Toolbar.Menu
              title={botModel.label}
              accessibilityLabel={botModel.accessibilityLabel}
              disabled={botModel.disabled}
            >
              {botModel.items.map((item) => (
                <Toolbar.MenuAction
                  key={item.id}
                  isOn={item.selected}
                  subtitle={item.subtitle}
                  onPress={() => botModel.select(item.id)}
                >
                  <Toolbar.Label>{item.title}</Toolbar.Label>
                </Toolbar.MenuAction>
              ))}
            </Toolbar.Menu>
          ) : null}
          <Toolbar.Button
            accessibilityLabel="New task"
            icon="square.and.pencil"
            onPress={props.onStartNewTask}
          />
        </Toolbar>
      ) : null}
      {Platform.OS === "android" ? (
        <AndroidScreenHeader
          title={props.botMode === "bot" ? "GOAT Bot" : "Threads"}
          trailing={
            props.botMode === "bot" && botModel ? <GoatBotModelAndroidMenu menu={botModel} /> : null
          }
        />
      ) : null}
      <WorkspaceEmptyDetail
        onAddConnection={
          Platform.OS === "android" && !props.hasConnections ? props.onAddConnection : undefined
        }
        onStartNewTask={
          Platform.OS === "android" && props.primarySidebarVisible
            ? undefined
            : props.onStartNewTask
        }
      />
    </>
  );
}

export function HomeRouteScreen() {
  const { width: windowWidth } = useWindowDimensions();
  const nativePrimaryColumn = use(NativePrimaryColumnContext);
  const columnMetrics = useNativeColumnLayoutMetrics();
  const deviceType = useDeviceType();
  const headerWidth = nativePrimaryColumn ? (columnMetrics?.width ?? windowWidth) : windowWidth;
  const { layout, panes, primarySidebarSearchQuery, setPrimarySidebarSearchQuery, startNewTask } =
    useAdaptiveWorkspaceLayout();
  const botHome = useMobileGoatBotModeButton();
  const compactBot = !layout.usesSplitView && botHome.mode === "bot";
  const selectDetail = useSelectWorkspaceDetail();
  const projects = useProjects();
  // Streaming turns rewrite thread shells many times a second. While a Thread
  // covers Home, rebuilding this list is invisible work.
  const tabActive = use(NativeWorkspaceTabActivityContext)?.active ?? true;
  const { visible: routeVisible, runWhenCovered } = useHomeRouteVisibility();
  const visible = routeVisible && tabActive;
  const threads = useLaunchingThreads(
    useAtomValueWhileVisible(
      steadyNavigationThreadShellsAtom,
      tabActive &&
        (layout.usesSplitView
          ? nativePrimaryColumn !== null && panes.primarySidebarVisible
          : visible && !compactBot),
    ),
  );
  const { environments: workspaceEnvironments, state: catalogState } = useWorkspaceState();
  const { savedConnectionsById } = useSavedRemoteConnections();
  const navigation = useNavigation();
  const selectTab = useSelectWorkspaceTab();
  const workspace = useWorkspaceTabs();
  const [localSearchQuery, setLocalSearchQuery] = useState("");
  const searchQuery =
    Platform.OS === "android"
      ? primarySidebarSearchQuery
      : (workspace?.state.tabs.threads.query ?? localSearchQuery);
  const setSearchQuery = (query: string) => {
    if (Platform.OS === "android") setPrimarySidebarSearchQuery(query);
    else if (workspace) workspace.dispatch({ type: "query", query, tab: "threads" });
    else setLocalSearchQuery(query);
  };
  // Split layouts keep the query; only the stacked layout opens the thread over the list.
  // Android's search field keeps its own open state, which a cleared query would leave open.
  const clearsSearchOnOpen = Platform.OS !== "android" && !layout.usesSplitView;
  const selectThreadRoute = useCallback(
    (params: ReactNavigation.RootParamList["Thread"]) => {
      if (searchQuery !== "" && clearsSearchOnOpen && workspace) {
        const { searchEntryOffset } = workspace.state.tabs.threads;
        runWhenCovered(() => {
          workspace.recordScrollOffset("threads", searchEntryOffset);
          workspace.dispatch({ type: "cancel", tab: "threads" });
        });
      }
      selectDetail({ name: "Thread", params });
    },
    [searchQuery, clearsSearchOnOpen, workspace, runWhenCovered, selectDetail],
  );
  const handleSelectThread = useCallback(
    (thread: EnvironmentThreadShell) =>
      selectThreadRoute({
        environmentId: String(thread.environmentId),
        threadId: String(thread.id),
      }),
    [selectThreadRoute],
  );
  const handleNewThreadOnBranch = useCallback(
    (thread: EnvironmentThreadShell) => {
      selectThreadRoute({
        draft: {
          requestId: uuidv4(),
          environmentId: String(thread.environmentId),
          projectId: String(thread.projectId),
          branch: thread.branch,
          worktreePath: thread.worktreePath,
        },
      });
    },
    [selectThreadRoute],
  );

  useEffect(() => {
    void checkForAppUpdateOnLaunch();
    startAppUpdateForegroundRecheck();
  }, []);

  const {
    archiveThread,
    confirmDeleteThread,
    settleThread,
    snoozeThread,
    unsnoozeThread,
    pinThread,
    unpinThread,
    setThreadAutoSettle,
    moveThread,
    renameThread,
    regenerateThreadTitle,
    markThreadUnread,
    unsettleThread,
  } = useThreadListActions();
  const pendingTasks = usePendingNewTasks();
  const { openPendingTask, confirmDeletePendingTask } =
    usePendingTaskListActions(selectThreadRoute);
  const environments = useMemo(
    () => homeListFilterEnvironments(workspaceEnvironments),
    [workspaceEnvironments],
  );
  const availableEnvironmentIds = useMemo(
    () => new Set(environments.map((environment) => environment.environmentId)),
    [environments],
  );
  const {
    options: listOptions,
    setSelectedEnvironmentId,
    setSelectedProjectKey,
  } = useHomeListOptions(availableEnvironmentIds);
  const selectedEnvironmentId = listOptions.selectedEnvironmentId;
  const projectScopeKey = listOptions.selectedProjectKey;
  const resolvedProjectKey = resolveScratchProjectScopeKey(projectScopeKey, projects, {
    sidebarProjectGroupingMode: listOptions.projectGroupingMode,
    sidebarProjectGroupingOverrides: {},
  });
  useEffect(() => {
    if (resolvedProjectKey !== projectScopeKey) {
      setSelectedProjectKey(resolvedProjectKey);
    }
  }, [projectScopeKey, resolvedProjectKey, setSelectedProjectKey]);
  const projectFilterOptions = useMemo(
    () =>
      homeProjectFilterOptions(
        buildHomeProjectScopes({
          projects,
          environmentId: selectedEnvironmentId,
          projectGroupingMode: listOptions.projectGroupingMode,
        }),
        threads,
      ),
    [listOptions.projectGroupingMode, projects, selectedEnvironmentId, threads],
  );
  const selectedProjectKey = projectFilterOptions.some(
    (project) => project.key === resolvedProjectKey,
  )
    ? resolvedProjectKey
    : null;

  if (layout.usesSplitView && !nativePrimaryColumn) {
    return (
      <SplitViewEmptyDetail
        botMode={botHome.mode}
        hasConnections={catalogState.hasConnections}
        primarySidebarVisible={panes.primarySidebarVisible}
        onAddConnection={() => openSettings(navigation, "SettingsEnvironmentNew")}
        onOpenNotes={() => navigation.navigate("Notes")}
        onStartNewTask={startNewTask}
      />
    );
  }

  const homeHeader = (
    <HomeHeader
      usesWorkspaceToolbar={workspace !== null}
      homeMode={botHome.mode}
      botKnown={botHome.known}
      onToggleHomeMode={botHome.toggle}
      environments={environments}
      projects={projectFilterOptions}
      searchQuery={searchQuery}
      selectedEnvironmentId={selectedEnvironmentId}
      selectedProjectKey={selectedProjectKey}
      onEnvironmentChange={setSelectedEnvironmentId}
      onProjectChange={setSelectedProjectKey}
      onOpenEnvironments={() => openSettings(navigation, "SettingsEnvironments")}
      onOpenSettings={() => selectTab("settings")}
      onSearchQueryChange={setSearchQuery}
      onStartNewTask={startNewTask}
    />
  );
  if (botHome.mode === "bot" && (!layout.usesSplitView || nativePrimaryColumn))
    return (
      <>
        {workspace !== null && Platform.OS === "ios" ? null : (
          <NativeStackScreenOptions
            options={{
              headerShown: Platform.OS !== "android",
              title: "GOAT Bot",
              headerTitle: "GOAT Bot",
            }}
          />
        )}
        {homeHeader}
        {/* On screen, tab included: the roster's refreshes and a New bot's chat follow real visibility. */}
        <MobileBotList showSegments={Platform.OS !== "android"} visible={visible} />
      </>
    );

  return (
    <AndroidHomeFabLayout
      disabled={workspace !== null && Platform.OS !== "android"}
      onStartNewTask={startNewTask}
    >
      <>
        {/* Screen options merge shallowly; restore the header after split view. */}
        {workspace !== null && Platform.OS === "ios" ? null : (
          <NativeStackScreenOptions
            optionsVersion={headerWidth}
            options={{
              ...getConnectionAwareBrandHeaderOptions({
                headerWidth,
                trailingItemCount:
                  (nativePrimaryColumn && deviceType === "pad" ? 2 : 1) + (botHome.known ? 1 : 0),
                onOpenEnvironments: () => openSettings(navigation, "SettingsEnvironments"),
              }),
              headerShown: Platform.OS !== "android",
            }}
          />
        )}
        {homeHeader}

        <HomeScreen
          catalogState={catalogState}
          environments={environments}
          onAddConnection={() => openSettings(navigation, "SettingsEnvironmentNew")}
          onArchiveThread={archiveThread}
          onDeleteThread={confirmDeleteThread}
          onSettleThread={settleThread}
          onSnoozeThread={snoozeThread}
          onUnsnoozeThread={unsnoozeThread}
          onUnsettleThread={unsettleThread}
          onPinThread={pinThread}
          onUnpinThread={unpinThread}
          onSetThreadAutoSettle={setThreadAutoSettle}
          onMoveThread={moveThread}
          onRenameThread={renameThread}
          onRegenerateThreadTitle={regenerateThreadTitle}
          onMarkThreadUnread={markThreadUnread}
          onEnvironmentChange={setSelectedEnvironmentId}
          onProjectChange={setSelectedProjectKey}
          onOpenDecisions={() => navigation.navigate("Decisions")}
          onOpenSettings={() => selectTab("settings")}
          onSearchQueryChange={setSearchQuery}
          onSelectThread={handleSelectThread}
          onSelectPendingTask={openPendingTask}
          onDeletePendingTask={confirmDeletePendingTask}
          onNewThreadOnBranch={handleNewThreadOnBranch}
          onNewThreadInProject={(project) => {
            selectThreadRoute({
              draft: {
                requestId: uuidv4(),
                environmentId: String(project.environmentId),
                projectId: String(project.id),
                title: project.title,
              },
            });
          }}
          onStartNewTask={startNewTask}
          pendingTasks={pendingTasks}
          projectFilterOptions={projectFilterOptions}
          projectGroupingMode={listOptions.projectGroupingMode}
          projects={projects}
          projectSortOrder={listOptions.projectSortOrder}
          savedConnectionsById={savedConnectionsById}
          searchQuery={searchQuery}
          selectedEnvironmentId={selectedEnvironmentId}
          selectedProjectKey={selectedProjectKey}
          threads={threads}
          visible={visible}
        />
        <ThreadUndoNotice visible={visible} />
      </>
    </AndroidHomeFabLayout>
  );
}
