import { useAtomValue } from "@effect/atom-react";
import { EnvironmentId, USAGE_CONTRACT_VERSION, type UsageProviderKind } from "@goat2/contracts";
import { cursorKeychainAccessEnvironments } from "@goat2/client-runtime/state/usage";
import {
  updatingProvidersLabel,
  usageEnvironmentProgress,
  usageLoadingState,
  usageProgress,
} from "@goat2/client-runtime/state/usage-progress";
import { isCompatibleUsageContractVersion, type DailyTotals } from "@goat2/shared/usageMerge";
import {
  enumerateDays,
  enumerateHourStarts,
  formatUsageContractMismatch,
  makeWindow,
  usageSourceMessages,
} from "@goat2/shared/usageFormat";
import { type RouteProp, useIsFocused, useRoute } from "@react-navigation/native";
import { lazy, Suspense, useRef, useState } from "react";
import { Platform, Pressable, RefreshControl, View } from "react-native";
import Animated, { FadeIn, ReduceMotion } from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { Menu } from "../../components/ui/Menu";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { SegmentedControl } from "../../components/ui/SegmentedControl";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import { environmentPresentations } from "../../state/presentation";
import { useUsage, type EnvironmentUsageStatus } from "../../state/usage";
import { withNativeGlassHeaderItem } from "../layout/native-glass-header-items";
import { SettingsScreen } from "../settings/components/SettingsScreen";
import { ChatGptUsageSummary } from "./ChatGptUsageSummary";
import { isGoat2PendingEnvironments, isGoat2SnapshotSummary } from "./snapshotUsage";
import type { UsageChartMetric } from "./usageChartData";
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
  const fleetVisible = useFleetTabVisible();
  const [selection, setSelection] = useState<{
    readonly params: string | undefined;
    readonly choice: UsageTab | null;
  }>(() => ({ params: props.tabParam, choice: null }));
  if (selection.params !== props.tabParam) {
    setSelection({ params: props.tabParam, choice: null });
  }
  const tab = resolveUsageTab({ choice: selection.choice, param: props.tabParam, fleetVisible });
  const setTab = (choice: UsageTab) => setSelection({ params: props.tabParam, choice });
  const [windowSelection, setWindowSelection] = useState(() => ({
    days: 30,
    window: makeWindow(30),
  }));
  const [metric, setMetric] = useState<UsageChartMetric>("tokens");
  const { days: windowDays, window } = windowSelection;
  const isPast24Hours = windowDays === 1;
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
  const limits = useRefreshLimits(selectedEnvironmentIds, isFocused && tab === "limits");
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

  const days = enumerateDays(window.sinceDay, window.untilDay);
  const useHourlyChart = isPast24Hours && (merged.hourly.length > 0 || merged.daily.length === 0);
  const chartDays =
    useHourlyChart && window.sinceTime !== undefined && window.untilTime !== undefined
      ? enumerateHourStarts(window.sinceTime, window.untilTime)
      : days;
  const chartTotals: readonly DailyTotals[] = useHourlyChart
    ? merged.hourly.map((hour) => ({
        day: hour.hourStart,
        costUsd: hour.costUsd,
        totalTokens: hour.totalTokens,
        byProvider: hour.byProvider,
      }))
    : merged.daily;

  const [refreshingUsage, setRefreshingUsage] = useState(false);
  const refreshingRef = useRef(false);
  const showingLimits = tab === "limits";
  const showingFleet = tab === "fleet";
  const progress = usageProgress(selectedEnvironments, {
    refreshing: refreshingUsage,
    providerLabel,
  });
  const loading = usageLoadingState(selectedEnvironments, refreshingUsage);
  const providerLoading = (provider: UsageProviderKind) =>
    loading.everyProvider || loading.providers.has(provider);

  const windowOptions = [
    { value: 1, label: "24h", accessibilityLabel: gt("Past 24 hours") },
    { value: 7, label: "7d", accessibilityLabel: gt("Past 7 days") },
    { value: 30, label: "30d", accessibilityLabel: gt("Past 30 days") },
    { value: 90, label: "90d", accessibilityLabel: gt("Past 90 days") },
  ] as const;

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

  const selectWindow = (nextDays: number) => {
    setWindowSelection({
      days: nextDays,
      window: makeWindow(nextDays, undefined, nextDays === 1 ? "hour" : "day"),
    });
  };
  const refreshWindow = () => {
    if (refreshingRef.current) return;
    const nextWindow = makeWindow(windowDays, undefined, isPast24Hours ? "hour" : "day");
    if (
      nextWindow.sinceDay !== window.sinceDay ||
      nextWindow.untilDay !== window.untilDay ||
      nextWindow.sinceTime !== window.sinceTime ||
      nextWindow.untilTime !== window.untilTime
    ) {
      setWindowSelection({ days: windowDays, window: nextWindow });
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
  const filterIcon =
    selectedEnvironmentIds === null
      ? "line.3.horizontal.decrease"
      : "line.3.horizontal.decrease.circle.fill";
  const environmentActions = [
    {
      id: "all",
      title: gt("All environments"),
      subtitle: undefined,
      state: selectedEnvironmentIds === null ? ("on" as const) : ("off" as const),
    },
    ...environments.map((environment) => ({
      id: environment.environmentId,
      title: environment.label,
      subtitle: usageEnvironmentStatus(environment, refreshingUsage, gt),
      state:
        selectedEnvironmentIds === null || selectedEnvironmentIds.has(environment.environmentId)
          ? ("on" as const)
          : ("off" as const),
    })),
  ];
  const selectEnvironment = (value: string) => {
    if (value === "all") {
      setSelectedEnvironmentIds(null);
      return;
    }
    const id = EnvironmentId.make(value);
    setSelectedEnvironmentIds((selected) => toggleUsageEnvironment(selected, environments, id));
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
          !showingFleet && (showingLimits || canReadDiagnostics) ? (
            <RefreshControl
              refreshing={showingLimits ? limits.refreshing : refreshingUsage}
              onRefresh={showingLimits ? () => void limits.refresh() : refreshWindow}
            />
          ) : undefined
        }
      >
        <SegmentedControl options={tabOptions} selected={tab} onSelect={setTab} role="tab" />
        <Animated.View
          key={tab}
          entering={FadeIn.duration(160).reduceMotion(ReduceMotion.System)}
          className="gap-6"
        >
          {showingFleet ? (
            <Suspense fallback={null}>
              <UsageFleetSection />
            </Suspense>
          ) : showingLimits ? (
            <UsageLimitsSection
              now={limits.now}
              failedLabels={limits.failedLabels}
              selectedEnvironmentIds={selectedEnvironmentIds}
              cursorPrompt={
                cursorAccessEnvironments.length > 0 ? (
                  <CursorEnableLimits
                    environments={cursorAccessEnvironments}
                    onEnabled={refreshAfterCursorEnable}
                  />
                ) : null
              }
            />
          ) : (
            <>
              {isGoat2Snapshot ? (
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
                    selected={windowDays}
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
                          periodLabel={windowDays === 1 ? "24h" : `${windowDays}d`}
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
        </Animated.View>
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
