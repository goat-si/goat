import { machineTransportId, threadMachineKey } from "../fleet/threadMachine";
import { uuidv4 } from "../../lib/uuid";
import { ThreadUndoNotice } from "./ThreadUndoNotice";
import { homeListFilterEnvironments } from "./home-list-filter-menu";
import { Toolbar } from "../../components/ui/Toolbar";
import { lazy, Suspense, use } from "react";
import {
  NativePrimaryColumnContext,
  NativeWorkspaceTabActivityContext,
} from "../../native/v5-workspace-context";
import { useNavigation } from "@react-navigation/native";
import { useCallback, useEffect, useMemo, useState } from "react";
import { Platform, useWindowDimensions } from "react-native";

import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { resolveScratchProjectScopeKey } from "@goat2/client-runtime/state/project-grouping";

import { NativeStackScreenOptions } from "../../native/StackHeader";
import { useProjects } from "../../state/entities";
import { steadyNavigationThreadShellsAtom } from "../../state/threads";
import { useHomePullRefresh } from "../../state/use-environment-pull-refresh";
import { useLaunchingThreads, usePendingNewTasks } from "../../state/use-pending-new-tasks";
import { useWorkspaceState } from "../../state/workspace";
import { useSavedRemoteConnections } from "../../state/use-remote-environment-registry";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";
import { useDeviceType, useNativeColumnLayoutMetrics } from "../../native/native-layout-metrics";
import { WorkspaceEmptyDetail } from "../layout/WorkspaceEmptyDetail";
import { AndroidScreenHeader } from "../../components/ui/AndroidScreenHeader";
import { useSafeGT } from "../../i18n/safeGT";
import { checkForAppUpdateOnLaunch, startAppUpdateForegroundRecheck } from "../updates/app-updates";
import { isAndroidSelfUpdateBuildEnabled } from "../../lib/androidSelfUpdate";
import { AndroidHomeFabLayout } from "./AndroidHomeFab";
import { HomeScreen } from "./HomeScreen";
import { HomeHeader } from "./HomeHeader";
import { useHomeListOptions } from "./home-list-options";
import { useAtomValueWhileVisible, useHomeRouteVisibility } from "./home-route-visibility";
import { buildHomeProjectScopes, homeProjectFilterOptions } from "./homeThreadList";
import { labelProjectFilterOptions, remoteMachineNames } from "./projectFilterLabels";
import { usePendingTaskListActions } from "./usePendingTaskListActions";
import { useThreadListActions } from "./useThreadListActions";
import { getConnectionAwareBrandHeaderOptions } from "./WorkspaceConnectionTitle";
import { MobileBotList } from "../goat-bot/MobileBotList";
import { useMobileGoatBotModeButton } from "../goat-bot/useMobileGoatBotHomeMode";
import { useMobileGoatBotModelMenu } from "../goat-bot/useMobileGoatBotModel";
import { GoatBotModelAndroidMenu } from "../goat-bot/GoatBotModelAndroidMenu";
import { useWorkspaceTabs } from "../workspace/WorkspaceTabsContext";
import { WorkspaceTabHeaderAboveContext } from "../workspace/workspace-tab-header-context";
import { openSettings } from "../settings/settings-navigation";
import { selectHubEnvironmentId } from "../connection/hubEnvironment";
import { useStoredHubEnvironment } from "../connection/useStoredHubEnvironment";
import { OfflineHubRecoveryBanner } from "../connection/OfflineHubRecoveryBanner";
import { useSelectWorkspaceTab } from "../workspace/useSelectWorkspaceTab";
import { useSelectWorkspaceDetail } from "../workspace/useSelectWorkspaceDetail";

const AndroidApkUpdateBanner = lazy(async () => ({
  default: (await import("../updates")).AndroidApkUpdateBanner,
}));

// A card can change without changing the filter labels or their activity order.
// Keep the same input to the list header in that case.
function createProjectOptionsSelector() {
  let previous: ReturnType<typeof labelProjectFilterOptions> = [];
  return (next: typeof previous) => {
    if (previous.length !== next.length || next.some((option, i) => {
      const old = previous[i]!;
      return option.key !== old.key || option.label !== old.label ||
        option.scratch !== old.scratch || option.machines !== old.machines;
    })) previous = next;
    return previous;
  };
}

export function HomeRouteScreen(props: { readonly onNewTerminal?: () => void }) {
  const { width: windowWidth } = useWindowDimensions();
  const nativePrimaryColumn = use(NativePrimaryColumnContext);
  const columnMetrics = useNativeColumnLayoutMetrics();
  const deviceType = useDeviceType();
  const headerWidth = nativePrimaryColumn ? (columnMetrics?.width ?? windowWidth) : windowWidth;
  const { layout, panes, primarySidebarSearchQuery, setPrimarySidebarSearchQuery, startNewTask } =
    useAdaptiveWorkspaceLayout();
  const workspace = useWorkspaceTabs();
  const tabHeaderAbove = use(WorkspaceTabHeaderAboveContext);
  const botHome = useMobileGoatBotModeButton();
  const botModel = useMobileGoatBotModelMenu();
  const compactBot = workspace === null && !layout.usesSplitView && botHome.mode === "bot";
  const selectDetail = useSelectWorkspaceDetail();
  // Streaming turns rewrite thread shells many times a second. While a Thread
  // covers Home, rebuilding this list is invisible work.
  const tabActive = use(NativeWorkspaceTabActivityContext)?.active ?? true;
  const { visible: routeVisible, runWhenCovered } = useHomeRouteVisibility();
  const visible = routeVisible && tabActive;
  const listVisible =
    tabActive &&
    (layout.usesSplitView
      ? nativePrimaryColumn !== null && panes.primarySidebarVisible
      : visible && !compactBot);
  const projects = useProjects(listVisible);
  const threads = useLaunchingThreads(
    useAtomValueWhileVisible(steadyNavigationThreadShellsAtom, listVisible),
  );
  const { environments: workspaceEnvironments, state: catalogState } = useWorkspaceState(
    visible || listVisible,
  );
  const { savedConnectionsById } = useSavedRemoteConnections();
  const savedHub = useStoredHubEnvironment();
  const navigation = useNavigation();
  const gt = useSafeGT();
  const selectTab = useSelectWorkspaceTab();
  const pullRefresh = useHomePullRefresh();
  const [localSearchQuery, setLocalSearchQuery] = useState("");
  const usesAndroidSidebarSearch = Platform.OS === "android" && !tabHeaderAbove;
  const searchQuery = usesAndroidSidebarSearch
    ? primarySidebarSearchQuery
    : (workspace?.state.tabs.threads.query ?? localSearchQuery);
  const setSearchQuery = (query: string) => {
    if (usesAndroidSidebarSearch) setPrimarySidebarSearchQuery(query);
    else if (workspace) workspace.dispatch({ type: "query", query, tab: "threads" });
    else setLocalSearchQuery(query);
  };
  // Split layouts keep the query; only the stacked layout opens the thread over the list.
  // Android's split-sidebar search keeps its own open state, which a cleared query would leave open.
  const clearsSearchOnOpen = !usesAndroidSidebarSearch && !layout.usesSplitView;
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
    (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) =>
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
    () =>
      new Set([
        ...environments.map((environment) => environment.environmentId),
        ...threads.map(threadMachineKey),
      ]),
    [environments, threads],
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
  const [selectOptions] = useState(createProjectOptionsSelector);
  const projectFilterOptions = useMemo(() => {
    const scopes = buildHomeProjectScopes({
      projects,
      environmentId:
        selectedEnvironmentId === null ? null : machineTransportId(selectedEnvironmentId),
      projectGroupingMode: listOptions.projectGroupingMode,
    });
    // GOAT 2: "No project" and the machines of a row that spans several or shares its name.
    return selectOptions(labelProjectFilterOptions({
      options: homeProjectFilterOptions(scopes, threads),
      scopes,
      environmentLabels: new Map(
        environments.map((environment) => [String(environment.environmentId), environment.label]),
      ),
      remoteMachineNames: remoteMachineNames(threads),
    }));
  }, [environments, listOptions.projectGroupingMode, projects, selectedEnvironmentId, threads, selectOptions]);
  const selectedProjectKey = projectFilterOptions.some(
    (project) => project.key === resolvedProjectKey,
  )
    ? resolvedProjectKey
    : null;

  const apkBanner = visible && isAndroidSelfUpdateBuildEnabled() ? (
    <Suspense fallback={null}>
      <AndroidApkUpdateBanner className="mx-4 mb-2" />
    </Suspense>
  ) : null;

  if (layout.usesSplitView && !nativePrimaryColumn) {
    const legacyBotSplit = workspace === null && botHome.mode === "bot";
    return (
      <>
        <NativeStackScreenOptions
          options={
            Platform.OS === "android"
              ? { headerShown: false }
              : {
                  title: legacyBotSplit ? "GOAT Bot" : "",
                  headerTitle: legacyBotSplit ? "GOAT Bot" : "",
                  unstable_headerLeftItems: () => [],
                  headerSearchBarOptions: undefined,
                  unstable_headerRightItems: () => [],
                  unstable_headerToolbarItems: () => [],
                }
          }
        />
        {Platform.OS === "ios" ? (
          <Toolbar placement="left">
            {workspace === null ? (
              <Toolbar.Button
                accessibilityLabel={gt("Open notes")}
                icon="doc.text"
                onPress={() => navigation.navigate("Notes")}
              />
            ) : null}
            {legacyBotSplit && botModel ? (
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
              accessibilityLabel={gt("New task")}
              icon="square.and.pencil"
              onPress={startNewTask}
            />
          </Toolbar>
        ) : null}
        {Platform.OS === "android" ? (
          <AndroidScreenHeader
            title={legacyBotSplit ? "GOAT Bot" : gt("Threads")}
            trailing={
              legacyBotSplit && botModel ? <GoatBotModelAndroidMenu menu={botModel} /> : null
            }
          />
        ) : null}
        {apkBanner}
        <WorkspaceEmptyDetail
          onAddConnection={
            Platform.OS === "android" && !catalogState.hasConnections
              ? () => openSettings(navigation, "SettingsEnvironmentNew")
              : undefined
          }
          onStartNewTask={
            Platform.OS === "android" && panes.primarySidebarVisible ? undefined : startNewTask
          }
        />
      </>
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
  if (
    botHome.mode === "bot" &&
    workspace === null &&
    (!layout.usesSplitView || nativePrimaryColumn)
  )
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
        {apkBanner}
        {/* On screen, tab included: the roster's refreshes and a New bot's chat follow real visibility. */}
        <MobileBotList showSegments={Platform.OS !== "android"} visible={visible} />
      </>
    );

  return (
    <AndroidHomeFabLayout
      disabled={tabHeaderAbove || (workspace !== null && Platform.OS !== "android")}
      onStartNewTask={startNewTask}
    >
      <>
        {/* Screen options merge shallowly; restore the header after split view. */}
        {workspace !== null && (Platform.OS === "ios" || tabHeaderAbove) ? null : (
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
        {tabHeaderAbove && Platform.OS === "android" ? null : homeHeader}
        <OfflineHubRecoveryBanner
          catalogReady={!catalogState.isLoadingConnections}
          environments={workspaceEnvironments
            .filter((env) => !env.isRelayManaged)
            .map((env) => ({
              environmentId: env.environmentId,
              label: env.environmentLabel,
              connectionState: env.connectionState,
              isEnabled: env.isEnabled,
            }))}
          preferredHubId={selectHubEnvironmentId(
            workspaceEnvironments.filter((env) => !env.isRelayManaged),
            savedHub.storedHubId,
          )}
          onSwitchToMachine={setSelectedEnvironmentId}
          onPromoteToHub={savedHub.setHubEnvironment}
          onManageMachines={() => openSettings(navigation, "SettingsEnvironments")}
        />

        {apkBanner}
        <HomeScreen
          onNewTerminal={props.onNewTerminal}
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
          projectGroupingMode={listOptions.projectGroupingMode}
          projectOptions={projectFilterOptions}
          projects={projects}
          projectSortOrder={listOptions.projectSortOrder}
          pullRefresh={pullRefresh}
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
