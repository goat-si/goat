import { TransitionRows } from "../../components/ui/TransitionRows";
import { getMobileFleetSnapshots, subscribeMobileFleetSnapshots } from "@goat2/client/fleet-interest";
import { useAtomValue } from "@effect/atom-react";
import { type EnvironmentId, USAGE_CONTRACT_VERSION, type UsageProviderKind } from "@goat2/contracts";
import { cursorKeychainAccessEnvironments } from "@goat2/client-runtime/state/usage";
import {
  updatingProvidersLabel,
  usageEnvironmentProgress,
  usageLoadingState,
  usageProgress,
} from "@goat2/client-runtime/state/usage-progress";
import { isCompatibleUsageContractVersion, type DailyTotals } from "@goat2/shared/usageMerge";
import { buildDayTotalsHeatmap } from "@goat2/client-runtime/goat2/usage-ledger";
import {
  enumerateDays,
  enumerateHourStarts,
  formatUsageContractMismatch,
  usageSourceMessages,
} from "@goat2/shared/usageFormat";
import { type RouteProp, useIsFocused, useRoute } from "@react-navigation/native";
import { lazy, Suspense, use, useDeferredValue, useRef, useState, useSyncExternalStore } from "react";
import { Platform, Pressable, RefreshControl, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { Menu } from "../../components/ui/Menu";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { SegmentedControl } from "../../components/ui/SegmentedControl";
import { useSafeGT } from "../../i18n/safeGT";
import { useAppActive } from "../../lib/appState";
import { NativeWorkspaceTabActivityContext } from "../../native/v5-workspace-context";
import { cn } from "../../lib/cn";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import { environmentPresentations } from "../../state/presentation";
import { useFleetUsageReadings } from "../../state/fleetUsage";
import { usagePeers } from "./usagePeers";
import { UsagePeerLimits } from "./UsagePeerLimits";
import { useScopedUsageLedgerReader } from "../../state/scopedUsageLedger";
import { useUsage, type EnvironmentUsageStatus } from "../../state/usage";
import { withNativeGlassHeaderItem } from "../layout/native-glass-header-items";
import { SettingsScreen } from "../settings/components/SettingsScreen";
import { ChatGptUsageSummary } from "./ChatGptUsageSummary";
import {
  machineReportOf,
  scopedLedgerUsage,
  usageScopeTarget,
  type UsageScope,
  type MachineRef,
} from "./ledger/scopedLedgerView";
import {
  scopedNoticeText,
  UsageMachinesBreakdown,
  UsageScopeNotice,
  UsageScopePicker,
  usageScopeLabel,
} from "./ledger/UsageLedgerScope";
import { useScopedUsageLedger } from "./ledger/useScopedUsageLedger";
import {
  heatmapRangeOf,
  usageRangeWindow,
  type UsageRange,
} from "./ledger/usageRange";
import { isGoat2PendingEnvironments, isGoat2SnapshotSummary } from "./snapshotUsage";
import {
  formatChartColumn,
  groupChartColumns,
  hourlyCoversDays,
  trimLeadingIdleDays,
  type UsageChartMetric,
} from "./usageChartData";
import type { UsageChartKind } from "./UsageDailyChart";
import { toggleUsageEnvironment } from "./usageEnvironmentSelection";
import { UsageLimitsSection } from "./UsageLimitsPooled";
import { useRefreshLimits } from "./UsageLimitsSection";
import { PROVIDER_LABEL } from "./usageProviders";
import {
  ChartCard,
  CostSection,
  CursorEnableLimits,
  ModelsSection,
  ProviderSection,
  TotalsSection,
  UsageDim,
  UsageUpdating,
} from "./UsageRouteSections";
import { resolveUsageTab, usageTabOptions, type UsageTab } from "./usageTabs";
import { useFleetTabVisible } from "./useFleetTabVisible";

// Loaded on first open of the Fleet tab, so the screen and app start never evaluate it.
const UsageFleetSection = lazy(() => import("./fleet/UsageFleetSection"));

const providerLabel = (provider: UsageProviderKind) => PROVIDER_LABEL[provider];

type RoutedScope =
  | Exclude<UsageScope, { kind: "machine" }>
  | { kind: "machine"; machine: MachineRef; via: EnvironmentId; source: "peer" | "report" };

export function UsageRouteScreen(props: { readonly workspace?: boolean }) {
  const route = useRoute<RouteProp<{ Usage: { tab?: string } | undefined }, "Usage">>();
  return <UsageScreen workspace={props.workspace} tabParam={route.params?.tab} />;
}

function UsageScreen(props: {
  readonly workspace?: boolean;
  readonly tabParam: string | undefined;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const pairedFleetVisible = useFleetTabVisible();
  const snapshots = useSyncExternalStore(subscribeMobileFleetSnapshots, getMobileFleetSnapshots, getMobileFleetSnapshots);
  const [selection, setSelection] = useState<{
    readonly params: string | undefined;
    readonly choice: UsageTab | null;
  }>(() => ({ params: props.tabParam, choice: null }));
  if (selection.params !== props.tabParam) {
    setSelection({ params: props.tabParam, choice: null });
  }
  const setTab = (choice: UsageTab) => setSelection({ params: props.tabParam, choice });
  const [windowSelection, setWindowSelection] = useState<{
    readonly range: UsageRange;
    readonly window: ReturnType<typeof usageRangeWindow>;
  }>(() => ({ range: "7d", window: usageRangeWindow("7d") }));
  const [metric, setMetric] = useState<UsageChartMetric>("tokens");
  const [chartKind, setChartKind] = useState<UsageChartKind>("bar");
  const [longRangeView, setLongRangeView] = useState<"heatmap" | "chart">("heatmap");
  const [scope, setScope] = useState<RoutedScope>({ kind: "connected" });
  const { range, window } = windowSelection;
  const isPast24Hours = range === "1d";
  const heatmapRange = heatmapRangeOf(range);
  const [selectedEnvironmentIds, setSelectedEnvironmentIds] =
    useState<ReadonlySet<EnvironmentId> | null>(null);
  const { merged, environments, selectedEnvironments, isPending, refresh } = useUsage(
    window,
    selectedEnvironmentIds,
  );
  const presentations = useAtomValue(environmentPresentations.presentationsAtom);
  const isSnapshotSummary = isGoat2SnapshotSummary(selectedEnvironments);
  const isGoat2Snapshot =
    isSnapshotSummary || isGoat2PendingEnvironments(selectedEnvironments, presentations);
  const isFocused = useIsFocused();
  const connectedIds = environments.filter((env) => env.isConnected).map((env) => env.environmentId);
  const appActive = useAppActive();
  const workspaceActive = use(NativeWorkspaceTabActivityContext)?.active ?? true;
  const active = isFocused && appActive && workspaceActive;
  const peers = usagePeers(connectedIds, snapshots);
  const hasPeers = peers.length > 0;
  const fleetVisible = pairedFleetVisible || hasPeers;
  // A late Pen snapshot should not move a reader from Remaining into Fleet.
  const tab = resolveUsageTab({
    choice: selection.choice,
    param: props.tabParam ?? (pairedFleetVisible ? undefined : "limits"),
    fleetVisible,
  });
  const switchingTab = useDeferredValue(tab) !== tab;
  const settledRange = useDeferredValue(range);
  const settledMetric = useDeferredValue(metric);
  const settledScope = useDeferredValue(scope);
  const settledKind = useDeferredValue(chartKind);
  const settledView = useDeferredValue(longRangeView);
  const switchingChart = settledRange !== range || settledMetric !== metric ||
    settledScope !== scope || settledKind !== chartKind || settledView !== longRangeView;
  const showChart = tab === "usage" && !switchingTab && !switchingChart;
  const selectedPeer = scope.kind === "machine"
    ? peers.find((peer) => peer.via === scope.via && peer.machine.nodeId === scope.machine.nodeId)
    : undefined;
  // A fleet ledger also lists the relay itself. Its limits are already on the direct board.
  const directMachine = scope.kind === "machine"
    ? connectedIds.find((id) => snapshots.some((route) =>
        id === scope.via && route.environmentId === id && route.localNodeId === scope.machine.nodeId))
    : undefined;
  const directFilter = directMachine ? new Set([directMachine]) : selectedEnvironmentIds;
  const showDirect = scope.kind !== "machine" || directMachine !== undefined;
  const visiblePeers = peers.filter((peer) =>
    scope.kind === "machine" ? selectedPeer === peer : selectedEnvironmentIds === null,
  );
  const readings = useFleetUsageReadings(
    active && tab === "limits" ? [...new Set(visiblePeers.map((peer) => peer.via))] : [],
  );
  const limits = useRefreshLimits(directFilter, active && tab === "limits" && showDirect);
  const cursorAccessEnvironments = cursorKeychainAccessEnvironments(selectedEnvironments);
  const refreshAfterCursorEnable = () => {
    void refresh();
    void limits.refreshAfterEnable();
  };
  const sourceMessages = usageSourceMessages(
    selectedEnvironments.flatMap((environment) => environment.summary?.sources ?? []),
  );
  const selectedModel = merged.models.length === 1 ? merged.models[0] : undefined;
  const summaries = selectedEnvironments.flatMap((environment) =>
    environment.summary === null ? [] : [environment.summary],
  );
  const periodOnlyModel =
    selectedModel !== undefined &&
    (merged.totalTokens > 0 || merged.costUsd > 0) &&
    summaries.every((summary) => {
      if (summary.buckets.length === 0 && (summary.periodModels?.length ?? 0) === 0) return true;
      const include = summary.modelFilter?.include;
      return (
        include?.length === 1 &&
        include[0]?.model === selectedModel.model &&
        (include[0].provider === undefined || include[0].provider === selectedModel.provider)
      );
    }) &&
    summaries.every((summary) =>
      summary.buckets.every(
        (bucket) =>
          bucket.provider !== selectedModel.provider || bucket.model !== selectedModel.model,
      ),
    ) &&
    summaries.some((summary) =>
      summary.periodModels?.some(
        (model) => model.provider === selectedModel.provider && model.model === selectedModel.model,
      ),
    )
      ? selectedModel
      : undefined;
  const canReadDiagnostics = selectedEnvironments.some(
    (environment) => environment.canReadDiagnostics,
  );

  const days = showChart ? trimLeadingIdleDays(enumerateDays(window.sinceDay, window.untilDay), merged.daily, range === "all") : [];
  // Hours only when they add up to the day totals: a server that reports days only keeps the day as one column.
  const useHourlyChart =
    isPast24Hours && (hourlyCoversDays(merged.hourly, merged.daily) || merged.daily.length === 0);
  const connectedColumns = groupChartColumns(days, merged.daily);
  const chartDays =
    useHourlyChart && window.sinceTime !== undefined && window.untilTime !== undefined
      ? enumerateHourStarts(window.sinceTime, window.untilTime)
      : connectedColumns.keys;
  const chartTotals: readonly DailyTotals[] = useHourlyChart
    ? merged.hourly.map((hour) => ({
        day: hour.hourStart,
        costUsd: hour.costUsd,
        totalTokens: hour.totalTokens,
        byProvider: hour.byProvider,
      }))
    : connectedColumns.totals;

  const [refreshingUsage, setRefreshingUsage] = useState(false);
  const refreshingRef = useRef(false);
  const showingLimits = tab === "limits";
  const showingFleet = tab === "fleet";
  const showingTokens = !showingLimits && !showingFleet;

  // All machines and single machines are read through a connected host (query_usage machine / fleet over Pen).
  const ledgerHosts = selectedEnvironments
    .filter((environment) => environment.isConnected && environment.canReadDiagnostics)
    .map((environment) => ({ environmentId: environment.environmentId, label: environment.label }));
  const readScopedLedger = useScopedUsageLedgerReader();
  // Never send a peer's name or id to a different paired host if its relay goes away.
  const hiddenOn = (via: EnvironmentId, nodeId: string) =>
    snapshots.find((route) => route.environmentId === via)?.machines.some(({ status }) =>
      status.machine.nodeId === nodeId && (status.hidden || status.enabled === false),
    ) === true;
  const targetHosts = scope.kind === "machine"
    ? ledgerHosts.filter((host) => host.environmentId === scope.via &&
        (scope.source === "peer" ? selectedPeer !== undefined : !hiddenOn(scope.via, scope.machine.nodeId)))
    : ledgerHosts;
  const lostRoute = scope.kind === "machine" && targetHosts.length === 0;
  const scoped = useScopedUsageLedger(
    readScopedLedger,
    targetHosts,
    showingTokens ? usageScopeTarget(scope) : null,
  );
  const reportHost = scoped.fleetVia?.environmentId;
  const reported = reportHost === undefined ? [] : scoped.machines.filter(
    (entry) => !hiddenOn(reportHost, entry.machine.nodeId),
  );
  const selectMachine = (machine: MachineRef) => {
    const peer = peers.find((candidate) => candidate.machine.nodeId === machine.nodeId);
    if (peer) {
      setScope({ kind: "machine", machine: peer.machine, via: peer.via, source: "peer" });
    } else if (reportHost && reported.some((entry) => entry.machine.nodeId === machine.nodeId)) {
      setScope({ kind: "machine", machine, via: reportHost, source: "report" });
    }
  };
  const scopedMode = scope.kind !== "connected";
  const viaLabel = scoped.via?.label ?? targetHosts[0]?.label ?? null;
  const selectedReport =
    scope.kind === "machine" && scoped.ledger !== null
      ? machineReportOf(scoped.ledger, scope.machine.nodeId)
      : null;
  const scopedUsage =
    showChart && scopedMode &&
    scoped.ledger !== null &&
    (scope.kind === "fleet" || selectedReport?.status === "reporting")
      ? scopedLedgerUsage({
          ledger: scoped.ledger,
          range,
          metric,
          nowMs: Date.now(),
          timeZone: window.timeZone,
          label: usageScopeLabel(scope, gt),
        })
      : null;
  const scopedColumns =
    scopedUsage !== null && !scopedUsage.hourly
      ? groupChartColumns(scopedUsage.chartKeys, scopedUsage.chartTotals)
      : null;
  const scopedNotice = lostRoute ? gt("Offline") :
    scope.kind === "connected" || scoped.status === "local"
      ? null
      : scopedNoticeText({ scope, status: scoped.status, viaLabel, entry: selectedReport, gt });
  const showScopePicker =
    showingTokens && (scopedMode || (ledgerHosts.length > 0 && (!isGoat2Snapshot || hasPeers)));

  const showHeatmap = heatmapRange !== null && longRangeView === "heatmap";
  const connectedHeatmap =
    showChart && showHeatmap && !scopedMode && periodOnlyModel === undefined
      ? buildDayTotalsHeatmap(merged.daily, {
          range: heatmapRange,
          metric,
          nowMs: Date.now(),
          timeZone: window.timeZone,
        })
      : null;
  const chartView = showHeatmap ? "heatmap" : chartKind;
  const chartViewOptions = (heatmapRange !== null ? (["heatmap", "line", "bar"] as const) : (["line", "bar"] as const)).map(
    (value) => ({
      value,
      label: value === "heatmap" ? gt("Heatmap") : value === "line" ? gt("Line") : gt("Bar"),
    }),
  );
  const selectChartView = (view: "heatmap" | UsageChartKind) => {
    if (view === "heatmap") {
      setLongRangeView("heatmap");
      return;
    }
    setChartKind(view);
    if (heatmapRange !== null) setLongRangeView("chart");
  };
  const chartViewControl = (
    <SegmentedControl
      options={chartViewOptions}
      selected={chartView}
      onSelect={selectChartView}
      size="compact"
      className={heatmapRange !== null ? "w-[168px]" : "w-[112px]"}
    />
  );
  const progress = usageProgress(selectedEnvironments, {
    refreshing: refreshingUsage,
    providerLabel,
  });
  const loading = usageLoadingState(selectedEnvironments, refreshingUsage);
  const providerLoading = (provider: UsageProviderKind) =>
    loading.everyProvider || loading.providers.has(provider);

  const windowOptions = [
    { value: "1d", label: "1D", accessibilityLabel: gt("Today, by hour") },
    { value: "7d", label: "7D", accessibilityLabel: gt("Past 7 days") },
    { value: "30d", label: "30D", accessibilityLabel: gt("Past 30 days") },
    { value: "all", label: gt("All"), accessibilityLabel: gt("All time") },
  ] as const satisfies readonly { value: UsageRange; label: string; accessibilityLabel: string }[];

  const metricOptions = [
    { value: "tokens", label: gt("Tokens") },
    { value: "cost", label: gt("Cost") },
  ] as const satisfies readonly { value: UsageChartMetric; label: string }[];

  const tabOptions = usageTabOptions(fleetVisible).map((option) => ({
    ...option,
    label:
      option.value === "fleet"
        ? gt("Fleet")
        : option.value === "limits"
          ? gt("Remaining")
          : gt("Tokens & cost"),
  }));

  const selectWindow = (nextRange: UsageRange) => {
    setWindowSelection({ range: nextRange, window: usageRangeWindow(nextRange) });
  };
  const refreshWindow = () => {
    if (refreshingRef.current) return;
    const nextWindow = usageRangeWindow(range);
    if (
      nextWindow.sinceDay !== window.sinceDay ||
      nextWindow.untilDay !== window.untilDay ||
      nextWindow.sinceTime !== window.sinceTime ||
      nextWindow.untilTime !== window.untilTime
    ) {
      setWindowSelection({ range, window: nextWindow });
    }
    refreshingRef.current = true;
    setRefreshingUsage(true);
    void refresh(nextWindow).finally(() => {
      refreshingRef.current = false;
      setRefreshingUsage(false);
    });
  };

  const showEnvironmentFilter =
    !showingFleet && (environments.length > 0 || selectedEnvironmentIds !== null);
  const allSelected = selectedEnvironmentIds === null && (!scopedMode || (showingLimits && scope.kind === "fleet"));
  const filterIcon =
    allSelected
      ? "line.3.horizontal.decrease"
      : "line.3.horizontal.decrease.circle.fill";
  const environmentActions = [
    {
      id: "all",
      title: gt("All environments"),
      subtitle: undefined,
      state: allSelected ? ("on" as const) : ("off" as const),
    },
    ...(showingTokens && hasPeers && ledgerHosts.length > 0 ? [{
      id: "usage:fleet",
      title: gt("All machines"),
      subtitle: gt("Every machine a connected host reaches"),
      state: scope.kind === "fleet" ? ("on" as const) : ("off" as const),
    }] : []),
    ...environments.map((environment) => ({
      id: environment.environmentId,
      title: environment.label,
      subtitle: usageEnvironmentStatus(environment, refreshingUsage, gt),
      state:
        (showingLimits && directMachine === environment.environmentId) || allSelected ||
        (!scopedMode && selectedEnvironmentIds?.has(environment.environmentId))
          ? ("on" as const)
          : ("off" as const),
    })),
    ...peers.map((peer) => ({
      id: `peer:${peer.machine.nodeId}`,
      title: peer.machine.name || peer.machine.nodeId,
      subtitle: peer.online ? undefined : gt("Offline"),
      state: selectedPeer === peer || (allSelected && showingLimits) ? ("on" as const) : ("off" as const),
    })),
  ];
  const selectEnvironment = (value: string) => {
    if (value === "usage:fleet") {
      setSelectedEnvironmentIds(null);
      setScope({ kind: "fleet" });
      return;
    }
    const peer = peers.find((entry) => `peer:${entry.machine.nodeId}` === value);
    if (peer) {
      setSelectedEnvironmentIds(null);
      selectMachine(peer.machine);
      return;
    }
    if (value === "all") {
      setScope({ kind: "connected" });
      setSelectedEnvironmentIds(null);
      return;
    }
    const id = environments.find((env) => env.environmentId === value)?.environmentId;
    if (!id) return;
    setScope({ kind: "connected" });
    setSelectedEnvironmentIds((selected) =>
      hasPeers && (selected === null || scopedMode || (selected.size === 1 && selected.has(id)))
        ? new Set([id])
        : toggleUsageEnvironment(selected, environments, id),
    );
  };
  const environmentFilter = showEnvironmentFilter ? (
    <Menu
      accessible
      accessibilityRole="button"
      accessibilityLabel={gt("Filter usage environments")}
      title={gt("Environments")}
      actions={environmentActions}
      onPressAction={({ nativeEvent }) => selectEnvironment(nativeEvent.event)}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={gt("Filter usage environments")}
        className={cn(
          "items-center justify-center rounded-full",
          Platform.OS === "ios" ? "size-[28px]" : "size-[44px]",
        )}
      >
        <SymbolView name={filterIcon} size={22} tintColorClassName="accent-icon" />
      </Pressable>
    </Menu>
  ) : null;

  return (
    <SettingsScreen
      title={gt("Usage")}
      trailing={environmentFilter}
      workspaceRoot={props.workspace}
    >
      {Platform.OS === "ios" ? (
        <NativeStackScreenOptions
          optionsVersion={JSON.stringify({ showEnvironmentFilter, filterIcon, environmentActions })}
          options={{
            unstable_headerRightItems: () =>
              showEnvironmentFilter
                ? [
                    withNativeGlassHeaderItem({
                      accessibilityLabel: gt("Filter usage environments"),
                      icon: { name: filterIcon, type: "sfSymbol" },
                      label: "",
                      type: "menu",
                      menu: {
                        title: gt("Environments"),
                        items: environmentActions.map((action) => ({
                          type: "action" as const,
                          label: action.title,
                          description: action.subtitle,
                          state: action.state === "on" ? ("on" as const) : undefined,
                          onPress: () => selectEnvironment(action.id),
                        })),
                      },
                    }),
                  ]
                : [],
          }}
        />
      ) : null}
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        showsVerticalScrollIndicator={false}
        className="flex-1"
        contentContainerClassName="gap-6 px-5 pt-4"
        contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 18 }}
        refreshControl={
          showingTokens && scopedMode && !lostRoute ? (
            <RefreshControl refreshing={scoped.refreshing} onRefresh={() => void scoped.refresh()} />
          ) : !showingFleet && !lostRoute && (showingLimits ? showDirect : canReadDiagnostics) ? (
            <RefreshControl
              refreshing={showingLimits ? limits.refreshing : refreshingUsage}
              onRefresh={showingLimits ? () => void limits.refresh() : refreshWindow}
            />
          ) : undefined
        }
      >
        <SegmentedControl options={tabOptions} selected={tab} onSelect={setTab} role="tab" />
        <View key={tab} className="gap-6">
          {switchingTab ? <TransitionRows /> : showingFleet ? (
            <Suspense fallback={<TransitionRows />}>
              {peers.map(({ machine, online }) => (
                <Pressable
                  key={machine.nodeId}
                  accessibilityRole="button"
                  className="min-h-11 flex-row items-center justify-between"
                  onPress={() => {
                    setSelectedEnvironmentIds(null);
                    selectMachine(machine);
                    setTab("usage");
                  }}
                >
                  <Text className="text-sm font-goat-medium text-foreground">{machine.name || machine.nodeId}</Text>
                  <Text className="text-xs text-foreground-muted">{online ? gt("Tokens & cost") : gt("Offline")}</Text>
                </Pressable>
              ))}
              <UsageFleetSection />
            </Suspense>
          ) : showingLimits ? (
            <>
              {showDirect ? (
                <UsageLimitsSection
                  now={limits.now}
                  failedLabels={limits.failedLabels}
                  selectedEnvironmentIds={directFilter}
                  cursorPrompt={
                    cursorAccessEnvironments.length > 0 ? (
                      <CursorEnableLimits
                        environments={cursorAccessEnvironments}
                        onEnabled={refreshAfterCursorEnable}
                      />
                    ) : null
                  }
                />
              ) : !selectedPeer ? (
                <Text className="text-sm text-foreground-muted">{gt("No reading")}</Text>
              ) : null}
              {visiblePeers.map((peer) => (
                <UsagePeerLimits
                  key={peer.machine.nodeId}
                  peer={peer}
                  reading={readings.get(peer.via)?.get(peer.machine.nodeId)}
                  now={limits.now}
                />
              ))}
            </>
          ) : (
            <>
              {isGoat2Snapshot && !scopedMode ? (
                <View className="flex-row items-center justify-between gap-3">
                  <Text className="text-sm text-foreground-muted">
                    {gt("Live thread snapshots")}
                  </Text>
                  <SegmentedControl
                    options={metricOptions}
                    selected={metric}
                    onSelect={setMetric}
                    size="compact"
                    className="w-36"
                  />
                </View>
              ) : (
                <View className="gap-3 ios:flex-row ios:items-center">
                  <SegmentedControl
                    options={windowOptions}
                    selected={range}
                    onSelect={selectWindow}
                    size="compact"
                    className="w-full ios:flex-1"
                  />
                  <SegmentedControl
                    options={metricOptions}
                    selected={metric}
                    onSelect={setMetric}
                    size="compact"
                    className="w-full ios:w-36"
                  />
                </View>
              )}
              {showScopePicker ? (
                <UsageScopePicker
                  scope={scope}
                  machines={[
                    ...peers.filter((peer) => ledgerHosts.some((host) => host.environmentId === peer.via))
                      .map((peer) => peer.machine),
                    ...reported.filter((entry) => !peers.some((peer) => peer.machine.nodeId === entry.machine.nodeId))
                      .map((entry) => entry.machine),
                  ]}
                  viaLabel={viaLabel}
                  onSelect={(next) => next.kind === "machine" ? selectMachine(next.machine) : setScope(next)}
                />
              ) : null}
              {switchingChart ? <TransitionRows /> : scope.kind !== "connected" ? (
                scopedUsage !== null ? (
                  <View className="gap-6">
                    <ChartCard
                      merged={scopedUsage.merged}
                      days={scopedColumns?.keys ?? scopedUsage.chartKeys}
                      daily={scopedColumns?.totals ?? scopedUsage.chartTotals}
                      metric={metric}
                      sinceDay={window.sinceDay}
                      untilDay={window.untilDay}
                      isPast24Hours={false}
                      timeZone={window.timeZone}
                      periodLabel={range === "all" ? gt("All") : range}
                      kind={chartKind}
                      heatmap={showHeatmap ? scopedUsage.heatmap : null}
                      viewControl={chartViewControl}
                      {...(scopedUsage.hourly
                        ? {
                            formatLabel: (hour: string) => `${hour}:00`,
                            axisLabels: ["00:00", "23:00"] as const,
                          }
                        : {
                            formatLabel: formatChartColumn,
                            axisLabels: [
                              formatChartColumn(scopedColumns?.keys[0] ?? ""),
                              formatChartColumn(scopedColumns?.keys.at(-1) ?? ""),
                            ] as const,
                          })}
                    />
                    <ProviderSection
                      merged={scopedUsage.merged}
                      metric={metric}
                      cursorAccessEnvironments={[]}
                      showCursorEnvironment={false}
                      onCursorEnabled={refreshAfterCursorEnable}
                      loading={() => false}
                    />
                    <TotalsSection
                      merged={scopedUsage.merged}
                      isPast24Hours={isPast24Hours}
                      isSnapshot={false}
                      periodOnly={false}
                    />
                    <CostSection merged={scopedUsage.merged} />
                    <ModelsSection merged={scopedUsage.merged} metric={metric} loading={() => false} />
                    {/* A fleet can list dozens of machines, so By machine goes last and never pushes the chart away. */}
                    {scope.kind === "fleet" && scoped.ledger !== null ? (
                      <UsageMachinesBreakdown
                        report={{ ...scoped.ledger.scope, machines: reported }}
                        range={range}
                        metric={metric}
                        onSelectMachine={selectMachine}
                      />
                    ) : null}
                  </View>
                ) : scopedNotice !== null ? (
                  <UsageScopeNotice
                    message={scopedNotice}
                    status={selectedReport?.status ?? scoped.status}
                    onRetry={
                      scoped.status === "failed" || selectedReport?.status === "unreachable"
                        ? () => void scoped.refresh()
                        : null
                    }
                    onShowAllMachines={
                      scope.kind === "machine" && scoped.status !== "unsupported"
                        ? () => setScope({ kind: "fleet" })
                        : null
                    }
                  />
                ) : null
              ) : (
              <>
              <ChatGptUsageSummary selectedEnvironmentIds={selectedEnvironmentIds} />
              {merged.duplicateSources.length > 0 ? (
                <Text className="text-sm text-foreground-muted">
                  {gt(
                    "Counted once across environments sharing a transcript directory: {sources}",
                    {
                      sources: merged.duplicateSources.join(", "),
                    },
                  )}
                </Text>
              ) : null}
              {isPending ? (
                <Text className="py-16 text-center text-base text-foreground-muted">
                  {isGoat2Snapshot ? gt("Reading threads…") : gt("Scanning provider transcripts…")}
                </Text>
              ) : selectedEnvironments.length === 0 ? (
                <Text className="py-16 text-center text-base text-foreground-muted">
                  {environments.length === 0
                    ? gt("Connect an environment to see usage.")
                    : gt("Select an environment to see usage.")}
                </Text>
              ) : !canReadDiagnostics ? (
                <View className="gap-2 py-16">
                  {selectedEnvironments.map((environment) => (
                    <Text
                      key={environment.environmentId}
                      className="text-center text-base text-foreground-muted"
                    >
                      {selectedEnvironments.length > 1 ? `${environment.label}: ` : null}
                      {environment.error}
                    </Text>
                  ))}
                </View>
              ) : (
                <>
                  {sourceMessages.map((message) => (
                    <Text key={message} className="text-sm text-foreground-muted">
                      {message}
                    </Text>
                  ))}
                  <UsageUpdating busy={loading.partial} label={progress.label}>
                    {!isGoat2Snapshot ? (
                      <UsageDim dimmed={loading.partial}>
                        <ChartCard
                          merged={merged}
                          days={chartDays}
                          daily={chartTotals}
                          metric={metric}
                          sinceDay={window.sinceDay}
                          untilDay={window.untilDay}
                          isPast24Hours={isPast24Hours}
                          timeZone={window.timeZone}
                          periodOnlyModel={periodOnlyModel}
                          periodLabel={range === "all" ? gt("All") : range}
                          kind={chartKind}
                          heatmap={connectedHeatmap}
                          {...(useHourlyChart
                            ? {}
                            : {
                                formatLabel: formatChartColumn,
                                axisLabels: [
                                  formatChartColumn(chartDays[0] ?? window.sinceDay),
                                  formatChartColumn(chartDays.at(-1) ?? window.untilDay),
                                ] as const,
                              })}
                          viewControl={periodOnlyModel === undefined ? chartViewControl : undefined}
                        />
                      </UsageDim>
                    ) : null}
                    <ProviderSection
                      merged={merged}
                      metric={metric}
                      cursorAccessEnvironments={cursorAccessEnvironments}
                      showCursorEnvironment={selectedEnvironments.length > 1}
                      onCursorEnabled={refreshAfterCursorEnable}
                      loading={providerLoading}
                    />
                    <UsageDim dimmed={loading.partial} className="gap-6">
                      <TotalsSection
                        merged={merged}
                        isPast24Hours={isPast24Hours}
                        isSnapshot={isGoat2Snapshot}
                        periodOnly={periodOnlyModel !== undefined}
                      />
                      <CostSection merged={merged} />
                    </UsageDim>
                    <ModelsSection merged={merged} metric={metric} loading={providerLoading} />
                  </UsageUpdating>
                </>
              )}
              </>
              )}
            </>
          )}
        </View>
      </ScrollView>
    </SettingsScreen>
  );
}

function usageEnvironmentStatus(
  environment: EnvironmentUsageStatus,
  refreshing: boolean,
  gt: ReturnType<typeof useSafeGT>,
): string {
  if (
    environment.summary &&
    !isCompatibleUsageContractVersion(environment.summary.contractVersion, USAGE_CONTRACT_VERSION)
  ) {
    return formatUsageContractMismatch(environment.label, {
      direction:
        environment.summary.contractVersion < USAGE_CONTRACT_VERSION
          ? "serverBehind"
          : "clientBehind",
    });
  }
  if (environment.error)
    return environment.summary
      ? gt("{error} Showing saved totals.", { error: environment.error })
      : environment.error;
  if (!environment.isConnected)
    return environment.summary
      ? gt("Disconnected · showing saved usage")
      : gt("Waiting for connection…");
  const progress = usageEnvironmentProgress(environment, refreshing);
  if (progress.phase === "loading") return gt("Loading usage…");
  if (progress.phase === "stale") return gt("Updating usage…");
  if (progress.phase === "partway")
    return updatingProvidersLabel(progress.providers, providerLabel);
  return gt("Usage up to date");
}
